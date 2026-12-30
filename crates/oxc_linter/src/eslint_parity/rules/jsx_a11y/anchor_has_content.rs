use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::jsx_a11y::{Attributes, element_type, has_accessible_child},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct AnchorHasContent(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Config {
    /// Components to check like `a`.
    components: Vec<String>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires content in a link.
    ///
    /// ### Why is this bad?
    ///
    /// A screen reader has nothing to say for an empty link.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <a />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <a>Home</a>
    /// ```
    AnchorHasContent,
    jsx_a11y,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Require content in links.",
);

impl Rule for AnchorHasContent {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        if !element_type(element, ctx)
            .is_some_and(|name| name == "a" || self.0.components.contains(&name))
        {
            return;
        }
        let AstKind::JSXElement(parent) = ctx.nodes().parent_kind(node.id()) else { return };
        if has_accessible_child(parent, ctx)
            || Attributes::new(&element.attributes, ctx).has_any(&["title", "aria-label"])
        {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn(
                "Anchors must have content and the content must be accessible by a screen reader.",
            )
            .with_label(element.span),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<AnchorHasContent>();
}
