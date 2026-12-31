use std::{cell::Cell, sync::LazyLock};

use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{JSXChild, JSXOpeningElement},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        ecma_regex::EcmaRegex,
        js_text::{jsx_child_text, units},
        jsx_a11y::{
            Value, element_type, get_prop, is_hidden_from_screen_reader, literal_prop_value,
        },
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct AccessibleEmoji;

/// The original takes an object and reads nothing from it.
#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[expect(clippy::empty_structs_with_brackets, reason = "serde reads `{}` only into this form")]
pub struct Config {}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires an emoji in JSX text to stand in a `span` with `role="img"` and a label.
    ///
    /// ### Why is this bad?
    ///
    /// A screen reader may skip the emoji, or read a name that says little.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <span>🐼</span>;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <span role="img" aria-label="Panda">🐼</span>;
    /// ```
    AccessibleEmoji,
    jsx_a11y,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce that emojis are accessible.",
);

/// The `source` of `emoji-regex` 9.2.2, which the original searches with.
///
/// Copyright Mathias Bynens <https://mathiasbynens.be/>, under the MIT license:
///
/// Permission is hereby granted, free of charge, to any person obtaining
/// a copy of this software and associated documentation files (the
/// "Software"), to deal in the Software without restriction, including
/// without limitation the rights to use, copy, modify, merge, publish,
/// distribute, sublicense, and/or sell copies of the Software, and to
/// permit persons to whom the Software is furnished to do so, subject to
/// the following conditions:
///
/// The above copyright notice and this permission notice shall be
/// included in all copies or substantial portions of the Software.
///
/// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
/// EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
/// MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
/// NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE
/// LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION
/// OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION
/// WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
static EMOJI: LazyLock<EcmaRegex> = LazyLock::new(|| {
    EcmaRegex::new(include_str!("emoji_regex.txt").trim_end(), "g").expect("the pattern is valid")
});

impl Rule for AccessibleEmoji {
    fn run_once(&self, ctx: &LintContext<'_>) {
        // The original keeps one global regular expression per file, and never resets its
        // `lastIndex`. A search starts where the last match ended, so it can miss an emoji.
        let last_index = Cell::new(0);
        for node in ctx.nodes() {
            let AstKind::JSXOpeningElement(element) = node.kind() else { continue };
            let AstKind::JSXElement(parent) = ctx.nodes().parent_kind(node.id()) else { continue };
            // Only the first run of text among the children is looked at
            let Some(text) = parent.children.iter().find_map(|child| match child {
                JSXChild::Text(text) => Some(text),
                _ => None,
            }) else {
                continue;
            };
            let text = jsx_child_text(text, ctx);
            // Every emoji has a character outside of ASCII, and a failed search starts over. This
            // skips the search, and in most projects the compile of the large expression too
            if text.is_ascii() {
                last_index.set(0);
                continue;
            }
            if EMOJI.test_units(units(&text), &last_index) {
                check(element, ctx);
            }
        }
    }
}

/// Reports an element with an emoji that a screen reader cannot read out.
fn check<'a>(element: &JSXOpeningElement<'a>, ctx: &LintContext<'a>) {
    // The original crashes on a type that is no string
    let Some(element_type) = element_type(element, ctx) else { return };
    let attributes = &element.attributes;
    // A hidden emoji is decoration
    if is_hidden_from_screen_reader(&element_type, attributes, ctx) {
        return;
    }
    let role = get_prop(attributes, "role").map(|prop| literal_prop_value(&prop, ctx));
    let has_label = get_prop(attributes, "aria-label").is_some()
        || get_prop(attributes, "aria-labelledby").is_some();
    if has_label && role == Some(Value::String("img".to_string())) && element_type == "span" {
        return;
    }
    ctx.diagnostic(
        OxcDiagnostic::warn("Emojis should be wrapped in <span>, have role=\"img\", and have an accessible description with aria-label or aria-labelledby.")
            .with_label(element.span),
    );
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<AccessibleEmoji>();
}
