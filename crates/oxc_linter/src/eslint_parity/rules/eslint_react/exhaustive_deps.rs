use schemars::JsonSchema;
use serde::Deserialize;

use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        ecma_regex::EcmaRegex,
        eslint_react::Settings,
        exhaustive_deps::{Options, check},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct ExhaustiveDeps(Box<Config>);

#[derive(Debug, Default, Clone)]
struct Config {
    options: Options,
    additional_hooks: Option<EcmaRegex>,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct ExhaustiveDepsConfig {
    /// Pattern for the names of more Hooks to check. Their first argument must be the callback, and
    /// the second one the dependencies. Without it, the rule reads
    /// `settings["react-x"].additionalEffectHooks`.
    additional_hooks: String,
    /// Fix the dependencies with `--fix`. The new dependencies can make an effect run forever.
    #[serde(rename = "enableDangerousAutofixThisMayCauseInfiniteLoops")]
    enable_dangerous_autofix: bool,
    /// Names of Hooks that get their dependencies from the React Compiler.
    #[serde(rename = "experimental_autoDependenciesHooks")]
    auto_dependencies_hooks: Vec<String>,
    /// Report effects without a second argument.
    require_explicit_effect_deps: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Compares the dependency array of Hooks such as `useEffect` and `useMemo` with the values that
    /// their callback reads.
    ///
    /// ### Why is this bad?
    ///
    /// React runs the callback again only if a dependency changed. If one is missing, the callback
    /// keeps working with old props and old state.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function Title({ text }) {
    ///   useEffect(() => {
    ///     document.title = text;
    ///   }, []);
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function Title({ text }) {
    ///   useEffect(() => {
    ///     document.title = text;
    ///   }, [text]);
    /// }
    /// ```
    ExhaustiveDeps,
    eslint_react,
    correctness,
    fix_suggestion,
    alias = "x-exhaustive-deps",
    config = ExhaustiveDepsConfig,
    version = "1.100.0",
    short_description = "Verify the dependency lists of Hooks like `useEffect`.",
);

impl Rule for ExhaustiveDeps {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        let config =
            serde_json::from_value::<DefaultRuleConfig<ExhaustiveDepsConfig>>(value)?.into_inner();
        let additional_hooks = (!config.additional_hooks.is_empty())
            .then(|| EcmaRegex::new(&config.additional_hooks, ""))
            .transpose()
            .map_err(serde::de::Error::custom)?;
        let options = Options {
            enable_dangerous_autofix: config.enable_dangerous_autofix,
            auto_dependencies_hooks: config.auto_dependencies_hooks,
            require_explicit_effect_deps: config.require_explicit_effect_deps,
            unstable_hooks: None,
        };
        Ok(Self(Box::new(Config { options, additional_hooks })))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        // The option wins over the setting that all rules of the plugin share
        let settings = Settings::from_context(ctx);
        let from_settings = settings.additional_effect_hooks.matcher();
        check(ctx, &self.0.options, &|name| match &self.0.additional_hooks {
            Some(pattern) => pattern.is_match(name),
            None => from_settings.is_match(name),
        });
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ExhaustiveDeps>();
}
