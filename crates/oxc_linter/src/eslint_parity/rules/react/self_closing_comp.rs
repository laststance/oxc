use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{JSXChild, JSXElement, JSXElementName},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{source_code::is_whitespace, utils::js_text::jsx_child_text},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct SelfClosingComp(Config);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct Config {
    /// Check components.
    component: bool,
    /// Check HTML elements.
    html: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { component: true, html: true }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires an element without children to close itself.
    ///
    /// ### Why is this bad?
    ///
    /// A closing tag around nothing is noise.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <Hello name="John"></Hello>;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <Hello name="John" />;
    /// ```
    SelfClosingComp,
    react,
    style,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Require self-closing tags for elements without children.",
);

/// Whether nothing stands between the tags, or only line breaks and spaces. A no-break space counts
/// as something.
fn is_empty(element: &JSXElement, ctx: &LintContext) -> bool {
    match element.children.as_slice() {
        [] => true,
        [JSXChild::Text(text)] => {
            let value = jsx_child_text(text, ctx);
            value.contains('\n')
                && value.chars().all(|char| is_whitespace(char) && char != '\u{a0}')
        }
        _ => false,
    }
}

impl Rule for SelfClosingComp {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXElement(element) = node.kind() else { return };
        let Some(closing) = &element.closing_element else { return };
        let opening = &element.opening_element;
        // A name that starts with a lowercase letter is one of HTML, such as `a.b` too
        let is_dom = opening.name.to_string().starts_with(|char: char| char.is_ascii_lowercase());
        let is_checked = if is_dom {
            self.0.html
        } else {
            self.0.component && !matches!(opening.name, JSXElementName::NamespacedName(_))
        };
        if !is_checked || !is_empty(element, ctx) {
            return;
        }
        // The fix writes ` />` from the `>` of the opening tag to the end of the closing tag
        let replaced = Span::new(opening.span.end - 1, closing.span.end);
        ctx.diagnostic_with_fix(
            OxcDiagnostic::warn("Empty components are self-closing").with_label(opening.span),
            |fixer| fixer.replace(replaced, " />"),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<SelfClosingComp>();
}
