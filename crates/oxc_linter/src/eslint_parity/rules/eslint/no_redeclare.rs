use schemars::JsonSchema;
use serde::Deserialize;

use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::typescript_extends_b::{RedeclareOptions, check_redeclarations},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoRedeclare(Config);

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Whether names such as `Object` count as declared already.
    builtin_globals: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { builtin_globals: true }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows declaring one name twice in the same scope.
    ///
    /// ### Why is this bad?
    ///
    /// Both declarations share one variable. The second one looks like a new variable, but
    /// overwrites the first.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// var count = 3;
    /// var count = 10;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// var count = 3;
    /// count = 10;
    /// ```
    NoRedeclare,
    eslint,
    pedantic,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow variable redeclaration.",
);

impl Rule for NoRedeclare {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext) {
        let options =
            RedeclareOptions { builtin_globals: self.0.builtin_globals, is_core_rule: true };
        check_redeclarations(options, ctx, <[_]>::to_vec);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoRedeclare>();
}
