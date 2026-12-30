use schemars::JsonSchema;
use serde::Deserialize;

use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        ecma_regex::EcmaRegex,
        rules_of_hooks::{Variant, check},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct RulesOfHooks;

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct RulesOfHooksConfig {
    /// Has no effect. The original accepts the option and reads
    /// `settings["react-hooks"].additionalEffectHooks` instead.
    #[serde(rename = "additionalHooks")]
    _additional_hooks: Option<Box<str>>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports calls of Hooks in places where React cannot keep track of them, such as conditions,
    /// loops, callbacks and functions that are neither a component nor a Hook.
    ///
    /// ### Why is this bad?
    ///
    /// React finds the state of a Hook by the order of the calls. If a render skips one, every Hook
    /// after it gets the state of another.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function Panel({ isOpen }) {
    ///   if (isOpen) {
    ///     useEffect(() => {});
    ///   }
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function Panel({ isOpen }) {
    ///   useEffect(() => {
    ///     if (isOpen) {}
    ///   });
    /// }
    /// ```
    RulesOfHooks,
    react,
    correctness,
    config = RulesOfHooksConfig,
    version = "1.100.0",
    short_description = "Enforce the Rules of Hooks.",
);

impl Rule for RulesOfHooks {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        // Only to refuse an option that the original refuses too
        serde_json::from_value::<DefaultRuleConfig<RulesOfHooksConfig>>(value).map(|_| Self)
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        let pattern = ctx
            .settings()
            .json
            .as_ref()
            .and_then(|settings| {
                settings.get("react-hooks")?.get("additionalEffectHooks")?.as_str()
            })
            .and_then(|pattern| EcmaRegex::new(pattern, "").ok());
        let is_additional_effect_hook =
            |name: &str| pattern.as_ref().is_some_and(|pattern| pattern.is_match(name));
        check(
            ctx,
            &Variant {
                sees_through_assertions: false,
                is_additional_effect_hook: &is_additional_effect_hook,
            },
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<RulesOfHooks>();
}
