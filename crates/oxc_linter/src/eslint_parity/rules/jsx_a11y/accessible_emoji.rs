use std::sync::LazyLock;

use cow_utils::CowUtils;
use lazy_regex::regex;
use regress::Regex;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{JSXChild, JSXOpeningElement},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_syntax::xml_entities::XML_ENTITIES;

use crate::{
    context::LintContext,
    eslint_parity::utils::jsx_a11y::{
        Value, decode_jsx, element_type, get_prop, is_hidden_from_screen_reader, literal_prop_value,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct AccessibleEmoji;

/// The original takes an object and reads nothing from it.
#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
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
static EMOJI: LazyLock<Regex> = LazyLock::new(|| {
    // `regress` reads two surrogate escapes in a row as one code point, which never matches
    // UTF-16 code units. An empty group keeps them apart.
    let pattern = regex!(r"(\\uD[89AB][0-9A-F]{2})(\\uD[C-F])")
        .replace_all(include_str!("emoji_regex.txt").trim_end(), "${1}(?:)${2}");
    Regex::new(&pattern).expect("the pattern is valid")
});

impl Rule for AccessibleEmoji {
    fn run_once(&self, ctx: &LintContext<'_>) {
        // The original keeps one global regular expression per file, and never resets its
        // `lastIndex`. A search starts where the last match ended, so it can miss an emoji.
        let mut last_index = 0;
        for node in ctx.nodes() {
            let AstKind::JSXOpeningElement(element) = node.kind() else { continue };
            let AstKind::JSXElement(parent) = ctx.nodes().parent_kind(node.id()) else { continue };
            // Only the first run of text among the children is looked at
            let Some(text) = parent.children.iter().find_map(|child| match child {
                JSXChild::Text(text) => Some(text.value.as_str()),
                _ => None,
            }) else {
                continue;
            };
            if has_emoji(&parsed_text(text, ctx), &mut last_index) {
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
    if is_hidden_from_screen_reader(&element_type, attributes) {
        return;
    }
    let role = get_prop(attributes, "role").map(|prop| literal_prop_value(&prop));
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

/// `RegExp.prototype.exec` with the `g` flag, as far as whether it finds anything.
fn has_emoji(text: &[u16], last_index: &mut usize) -> bool {
    let found = if *last_index <= text.len() {
        EMOJI.find_from_ucs2(text, *last_index).next()
    } else {
        None
    };
    *last_index = found.as_ref().map_or(0, regress::Match::end);
    found.is_some()
}

/// The UTF-16 text as ESLint's parser for this file reads it. Espree, which reads JavaScript,
/// turns a numeric entity into one code unit, and `\r\n` into `\n`.
fn parsed_text(raw: &str, ctx: &LintContext<'_>) -> Vec<u16> {
    if ctx.source_type().is_typescript() {
        return decode_jsx(raw).encode_utf16().collect();
    }
    // `jsx_readEntity` of `acorn-jsx`
    let raw = raw.cow_replace("\r\n", "\n");
    let mut units = Vec::new();
    let mut rest = raw.as_ref();
    while let Some(at) = rest.find('&') {
        units.extend(rest[..at].encode_utf16());
        rest = &rest[at + 1..];
        // It reads ten characters at most, the `;` included
        let end = rest.char_indices().take(10).find(|&(_, c)| c == ';').map(|(end, _)| end);
        if let Some((end, unit)) = end.and_then(|end| Some((end, entity(&rest[..end])?))) {
            units.push(unit);
            rest = &rest[end + 1..];
        } else {
            units.push(u16::from(b'&'));
        }
    }
    units.extend(rest.encode_utf16());
    units
}

/// The code unit of `#65`, `#x41` or `amp`.
fn entity(word: &str) -> Option<u16> {
    let Some(number) = word.strip_prefix('#') else {
        // Every named entity is in the Basic Multilingual Plane
        return u16::try_from(u32::from(*XML_ENTITIES.get(word)?)).ok();
    };
    let (digits, radix) = number.strip_prefix('x').map_or((number, 10), |hex| (hex, 16));
    if !digits.chars().all(|c| c.is_digit(radix)) {
        return None;
    }
    // `String.fromCharCode` keeps the low 16 bits
    u16::try_from(u64::from_str_radix(digits, radix).ok()? & 0xffff).ok()
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<AccessibleEmoji>();
}
