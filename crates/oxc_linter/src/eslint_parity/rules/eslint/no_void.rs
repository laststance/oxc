use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::UnaryOperator};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::estree_nodes::parent,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoVoid(Config);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Whether `void` may start a statement, as in `void promise;`.
    allow_as_statement: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows the `void` operator.
    ///
    /// ### Why is this bad?
    ///
    /// `void 0` is an old way to write `undefined`, and few readers know it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// if (value === void 0) {
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// if (value === undefined) {
    /// }
    /// ```
    NoVoid,
    eslint,
    restriction,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow `void` operators.",
);

impl Rule for NoVoid {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::UnaryExpression(unary) = node.kind() else { return };
        if unary.operator != UnaryOperator::Void
            || (self.0.allow_as_statement
                && matches!(parent(node.id(), ctx).kind(), AstKind::ExpressionStatement(_)))
        {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn("Expected 'undefined' and instead saw 'void'.")
                .with_label(unary.span),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoVoid>();
}
