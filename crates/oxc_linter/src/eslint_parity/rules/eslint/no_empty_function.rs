use oxc_ast::AstKind;
use oxc_macros::declare_oxc_lint;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::typescript_extends::{Allow, check_empty_function},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoEmptyFunction(Box<NoEmptyFunctionConfig>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct NoEmptyFunctionConfig {
    /// Kinds of functions that may be empty.
    allow: Vec<Allow>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows functions with an empty body and no comment in it.
    ///
    /// ### Why is this bad?
    ///
    /// An empty function is often code that was never written.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// function foo() {}
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// function foo() {
    ///   // nothing to do
    /// }
    /// ```
    NoEmptyFunction,
    eslint,
    restriction,
    tokens,
    suggestion,
    config = NoEmptyFunctionConfig,
    version = "1.100.0",
    short_description = "Disallow empty functions.",
);

impl Rule for NoEmptyFunction {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<NoEmptyFunctionConfig>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if !matches!(node.kind(), AstKind::Function(_) | AstKind::ArrowFunctionExpression(_)) {
            return;
        }
        check_empty_function(node, |kind| self.0.allow.contains(&kind), ctx);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoEmptyFunction>();
}
