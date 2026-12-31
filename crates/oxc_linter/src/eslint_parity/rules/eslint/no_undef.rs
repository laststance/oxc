use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::UnaryOperator};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::estree_nodes::parent,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoUndef(Config);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Whether to report a name in `typeof name` too.
    r#typeof: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports names that no declaration, no `globals` setting and no `/* global */` comment
    /// introduces.
    ///
    /// ### Why is this bad?
    ///
    /// Reading such a name throws a `ReferenceError`. Often it is a typo or a missing import.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const total = price + shiping;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// /* global shipping */
    /// const price = 10;
    /// const total = price + shipping;
    /// ```
    NoUndef,
    eslint,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description =
        "Disallow the use of undeclared variables unless mentioned in `/*global */` comments.",
);

impl Rule for NoUndef {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext) {
        let scopes = ctx.scope_manager();
        for reference in &scopes.global_scope().through {
            let identifier = scopes.references[*reference].identifier;
            if !self.0.r#typeof
                && matches!(
                    parent(identifier.node, ctx).kind(),
                    AstKind::UnaryExpression(unary) if unary.operator == UnaryOperator::Typeof
                )
            {
                continue;
            }
            ctx.diagnostic(
                OxcDiagnostic::warn(format!("'{}' is not defined.", identifier.name))
                    .with_label(identifier.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUndef>();
}
