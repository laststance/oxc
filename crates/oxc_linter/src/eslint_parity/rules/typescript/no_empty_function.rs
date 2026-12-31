use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::typescript_extends::{Allow, check_empty_function},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoEmptyFunction(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Kinds of functions that may be empty.
    allow: Vec<AllowOption>,
}

/// The extension rule has its own names for two kinds of constructors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(untagged)]
enum AllowOption {
    Constructor(AllowConstructor),
    Core(Allow),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum AllowConstructor {
    PrivateConstructors,
    ProtectedConstructors,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows empty functions.
    ///
    /// ### Why is this bad?
    ///
    /// An empty function looks like code that someone forgot to write.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// function foo() {}
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// function foo() {
    ///   // nothing to do
    /// }
    /// ```
    NoEmptyFunction,
    typescript,
    restriction,
    tokens,
    suggestion,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow empty functions.",
);

impl Rule for NoEmptyFunction {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if !matches!(node.kind(), AstKind::Function(_) | AstKind::ArrowFunctionExpression(_)) {
            return;
        }
        let has = |option| self.0.allow.contains(&option);
        let allows = |kind| {
            has(AllowOption::Core(kind))
                || match kind {
                    Allow::PrivateConstructors => {
                        has(AllowOption::Constructor(AllowConstructor::PrivateConstructors))
                    }
                    Allow::ProtectedConstructors => {
                        has(AllowOption::Constructor(AllowConstructor::ProtectedConstructors))
                    }
                    _ => false,
                }
        };
        check_empty_function(node, allows, ctx);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoEmptyFunction>();
}
