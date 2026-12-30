use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::jsx_a11y::{
        element_type, has_accessible_child, is_hidden_from_screen_reader,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct HeadingHasContent(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Config {
    /// Components to check like a heading.
    components: Vec<String>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires content in a heading.
    ///
    /// ### Why is this bad?
    ///
    /// Screen reader users move through a page by its headings, and an empty one says nothing.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <h1 />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <h1>Prices</h1>
    /// ```
    HeadingHasContent,
    jsx_a11y,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Require content in headings.",
);

impl Rule for HeadingHasContent {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        let Some(element_type) = element_type(element, ctx) else { return };
        if !matches!(element_type.as_str(), "h1" | "h2" | "h3" | "h4" | "h5" | "h6")
            && !self.0.components.contains(&element_type)
        {
            return;
        }
        let AstKind::JSXElement(parent) = ctx.nodes().parent_kind(node.id()) else { return };
        if has_accessible_child(parent, ctx)
            || is_hidden_from_screen_reader(&element_type, &element.attributes, ctx)
        {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn(
                "Headings must have content and the content must be accessible by a screen reader.",
            )
            .with_label(element.span),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<HeadingHasContent>();
}
