use schemars::JsonSchema;
use serde::Deserialize;

use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        ecma_regex::EcmaRegex,
        eslint_react::Settings,
        rules_of_hooks::{Variant, check},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct RulesOfHooks(Option<Box<EcmaRegex>>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct RulesOfHooksConfig {
    /// Pattern for the names of more effect Hooks. They may call what `useEffectEvent` returns.
    /// Without it, the rule reads `settings["react-x"].additionalEffectHooks`.
    additional_hooks: String,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports calls of Hooks in places where React cannot keep track of them, such as conditions,
    /// loops, callbacks and functions that are neither a component nor a Hook. Unlike
    /// `react/rules-of-hooks`, it also sees Hooks behind a type assertion, as in `useState!()`.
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
    eslint_react,
    correctness,
    alias = "x-rules-of-hooks",
    config = RulesOfHooksConfig,
    version = "1.100.0",
    short_description = "Enforce the Rules of Hooks.",
);

impl Rule for RulesOfHooks {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        let config =
            serde_json::from_value::<DefaultRuleConfig<RulesOfHooksConfig>>(value)?.into_inner();
        (!config.additional_hooks.is_empty())
            .then(|| EcmaRegex::new(&config.additional_hooks, "").map(Box::new))
            .transpose()
            .map(Self)
            .map_err(serde::de::Error::custom)
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        // The option wins over the setting that all rules of the plugin share
        let settings = Settings::from_context(ctx);
        let from_settings = settings.additional_effect_hooks.matcher();
        let is_additional_effect_hook = |name: &str| match &self.0 {
            Some(pattern) => pattern.is_match(name),
            None => from_settings.is_match(name),
        };
        check(
            ctx,
            &Variant {
                sees_through_assertions: true,
                is_additional_effect_hook: &is_additional_effect_hook,
            },
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<RulesOfHooks>();
}
