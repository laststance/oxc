use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::jsx_a11y::element_type,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoDistractingElements(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
pub struct Config {
    /// The elements to report, `marquee` and `blink` by default.
    elements: Option<Vec<String>>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `<marquee>` and `<blink>`.
    ///
    /// ### Why is this bad?
    ///
    /// Moving and blinking text is hard to read, and both elements are deprecated.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <marquee />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <div />
    /// ```
    NoDistractingElements,
    jsx_a11y,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow distracting elements.",
);

impl Rule for NoDistractingElements {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        let Some(element_type) = element_type(element, ctx) else { return };
        let is_listed = match &self.0.elements {
            Some(elements) => elements.contains(&element_type),
            None => element_type == "marquee" || element_type == "blink",
        };
        if is_listed {
            ctx.diagnostic(
                OxcDiagnostic::warn(format!(
                    "Do not use <{element_type}> elements as they can create visual accessibility issues and are deprecated."
                ))
                .with_label(element.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoDistractingElements>();
}
