use schemars::JsonSchema;
use serde::Deserialize;

use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        ecma_regex::EcmaRegex,
        eslint_react::Settings,
        exhaustive_deps::{HookConfigs, Options, StableResult, check},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct UnstableExhaustiveDeps(Box<Config>);

#[derive(Debug, Default, Clone)]
struct Config {
    options: Options,
    additional_hooks: Option<EcmaRegex>,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct UnstableExhaustiveDepsConfig {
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
    /// Describes Hooks of the project.
    hooks: Vec<HookOption>,
}

/// What a Hook of the project expects and returns.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct HookOption {
    /// Name of the Hook.
    name: String,
    /// Position of the callback in the arguments. Needs `dependenciesIndex`.
    closure_index: Option<usize>,
    /// Position of the dependencies in the arguments. Needs `closureIndex`.
    dependencies_index: Option<usize>,
    /// What the Hook returns without ever changing it: everything, or items of the array it returns.
    stable_result: Option<StableResultOption>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
enum StableResultOption {
    Whole(bool),
    Element(usize),
    Elements(Vec<usize>),
}

/// `getHookConfigs`: sorts the options by what they say about a Hook.
fn hook_configs(hooks: Vec<HookOption>) -> Result<HookConfigs, serde_json::Error> {
    let mut configs = HookConfigs::default();
    for hook in hooks {
        match (hook.closure_index, hook.dependencies_index) {
            (Some(callback), Some(dependencies)) if callback != dependencies => {
                configs.reactive.insert(hook.name.clone(), (callback, dependencies));
            }
            (Some(_), None) | (None, Some(_)) => {
                return Err(serde::de::Error::custom(
                    "`closureIndex` and `dependenciesIndex` need each other",
                ));
            }
            _ => {}
        }
        let stable = match hook.stable_result {
            Some(StableResultOption::Whole(true)) => StableResult::Whole,
            Some(StableResultOption::Element(index)) => StableResult::Elements(vec![index]),
            Some(StableResultOption::Elements(indexes)) => StableResult::Elements(indexes),
            Some(StableResultOption::Whole(false)) | None => continue,
        };
        configs.stable.insert(hook.name, stable);
    }
    Ok(configs)
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Works like `exhaustive-deps`, and the option `hooks` describes the Hooks of a project: where
    /// they take their dependencies, and which of their results never change.
    ///
    /// ### Why is this bad?
    ///
    /// React runs the callback of a Hook again only if a dependency changed. If one is missing, the
    /// callback keeps working with old props and old state.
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
    UnstableExhaustiveDeps,
    eslint_react,
    correctness,
    fix_suggestion,
    config = UnstableExhaustiveDepsConfig,
    version = "1.100.0",
    short_description =
        "Verify the dependency lists of Hooks, with support for Hooks of the project.",
);

impl Rule for UnstableExhaustiveDeps {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        let config =
            serde_json::from_value::<DefaultRuleConfig<UnstableExhaustiveDepsConfig>>(value)?
                .into_inner();
        let additional_hooks = (!config.additional_hooks.is_empty())
            .then(|| EcmaRegex::new(&config.additional_hooks, ""))
            .transpose()
            .map_err(serde::de::Error::custom)?;
        let options = Options {
            enable_dangerous_autofix: config.enable_dangerous_autofix,
            auto_dependencies_hooks: config.auto_dependencies_hooks,
            require_explicit_effect_deps: config.require_explicit_effect_deps,
            unstable_hooks: Some(hook_configs(config.hooks)?),
        };
        Ok(Self(Box::new(Config { options, additional_hooks })))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        // The option wins over the setting that all rules of the plugin share
        let settings = Settings::from_context(ctx);
        check(ctx, &self.0.options, &|name| match &self.0.additional_hooks {
            Some(pattern) => pattern.is_match(name),
            // Unlike `exhaustive-deps`, it starts anew for each name if the pattern has the flag `g`
            None => settings.additional_effect_hooks.matcher().is_match(name),
        });
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<UnstableExhaustiveDeps>();
}
