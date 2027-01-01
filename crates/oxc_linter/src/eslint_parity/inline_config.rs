//! Applies `/* eslint semi: "error" */` comments to the rules of their file.

use std::{borrow::Cow, sync::Arc};

use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::{Map, Value, json};

use oxc_diagnostics::OxcDiagnostic;

use super::{
    read_numbers_like_javascript,
    utils::config_comment::{is_severity, parse_config_comment, severity_of},
};
#[cfg(any(test, feature = "eslint_parity_cases"))]
use crate::ExternalOptionsId;
use crate::{
    AllowWarnDeny, ExternalPluginStore, Message, PossibleFixes, RuleConfig, RuleEnum,
    config::{OverrideRulesError, OxlintRules, ResolvedLinterState, plugins::plugin_display_name},
    context::ContextSubHost,
    utils::ReactCompilerEnvOptions,
};

/// Changes the rules of a file as its comments ask for.
///
/// The linter calls it with `eslintParity`, before it runs the rules.
///
/// @param `plugins` - The JS plugins. A comment sets the severity of their rules, but no options.
///
/// # Returns
/// The comments that ESLint refuses. It says nothing about the names of rules that Oxlint does not
/// know, because ESLint can still know them.
pub fn apply_config_comments(
    state: &mut ResolvedLinterState,
    hosts: &[ContextSubHost],
    plugins: &ExternalPluginStore,
) -> Vec<Message> {
    let mut problems = vec![];
    let mut configured = FxHashSet::default();
    for host in hosts {
        for comment in host.semantic().comments().iter().filter(|comment| comment.is_block()) {
            let text = comment.content_span().source_text(host.semantic().source_text());
            let Some(rules) = parse_config_comment(text) else { continue };
            let refused = match rules {
                Ok(rules) => rules
                    .into_iter()
                    .filter_map(|(name, setting)| {
                        InlineRule::new(name, setting).apply(state, &mut configured, plugins).err()
                    })
                    .collect(),
                Err(error) => vec![OxcDiagnostic::error(error)],
            };
            let span = comment.span.move_right(host.source_text_offset());
            problems.extend(
                refused
                    .into_iter()
                    .map(|error| Message::new(error.with_label(span), PossibleFixes::None)),
            );
        }
    }
    problems
}

/// The setting of one rule in a comment.
struct InlineRule {
    name: String,
    setting: Value,
}

impl InlineRule {
    fn new(name: String, mut setting: Value) -> Self {
        read_numbers_like_javascript(&mut setting);
        Self { name, setting }
    }

    /// # Errors
    /// Returns the error of ESLint for a setting that it refuses.
    fn apply(
        self,
        state: &mut ResolvedLinterState,
        configured: &mut FxHashSet<String>,
        plugins: &ExternalPluginStore,
    ) -> Result<(), OxcDiagnostic> {
        let severity = AllowWarnDeny::try_from(severity_of(&self.setting))
            .ok()
            .filter(|_| is_severity(severity_of(&self.setting)));
        let options = match &self.setting {
            Value::Array(parts) => parts.get(1..).unwrap_or_default(),
            _ => &[],
        };
        let Some(rules) = parse_rule(&self.name, options) else { return Ok(()) };
        let mut found = FxHashMap::default();
        let result = rules.override_rules_with(
            &mut found,
            &mut FxHashMap::default(),
            state.config.plugins,
            &mut ExternalPluginStore::new(false),
            true,
        );
        let refused = result.err().and_then(|errors| {
            errors.into_iter().find_map(|error| match error {
                OverrideRulesError::RuleConfiguration { message, .. } => Some(message),
                _ => None,
            })
        });
        let built_in = found.into_iter().next();
        let external = rules.rules.first().and_then(|rule| {
            let id = plugins.lookup_rule_id(&rule.plugin_name, &rule.rule_name).ok()?;
            state.external_rules.iter().position(|(other, ..)| *other == id)
        });
        if refused.is_none() && built_in.is_none() && external.is_none() {
            return Ok(());
        }

        let name = self.name;
        if configured.contains(&name) {
            let error = format!(
                "Rule \"{name}\" is already configured by another configuration comment in the preceding code. This configuration is ignored."
            );
            return Err(OxcDiagnostic::error(error).with_error_code_scope("eslint"));
        }
        let (plugin, rule) = rules.rules.first().map_or(("eslint", ""), |rule| {
            let plugin =
                if rule.is_core_rule() { "eslint" } else { plugin_display_name(&rule.plugin_name) };
            (plugin, rule.rule_name.as_str())
        });
        let invalid = |reason: &str| {
            let error =
                format!("Inline configuration for rule \"{name}\" is invalid:\n\t{reason}\n");
            let error = OxcDiagnostic::error(error);
            Err(error.with_error_code(plugin.to_string(), rule.to_string()))
        };
        let Some(severity) = severity else {
            return invalid(&format!(
                "Expected severity of \"off\", 0, \"warn\", 1, \"error\", or 2. You passed \"{}\".",
                to_text(&self.setting)
            ));
        };
        if let Some(reason) = refused {
            return invalid(&reason);
        }
        if let Some((rule, config)) = built_in {
            set_rule(state, rule, RuleConfig { severity, ..config }, options.is_empty());
        } else if let Some(index) = external {
            let mut rules = state.external_rules.to_vec();
            rules[index].2 = severity;
            rules.retain(|(.., severity)| severity.is_warn_deny());
            state.external_rules = Arc::from(rules);
        }
        configured.insert(name);
        Ok(())
    }
}

/// Reads the name and the options as an entry of a config file. The severity comes later.
fn parse_rule(name: &str, options: &[Value]) -> Option<OxlintRules> {
    let setting = std::iter::once(json!("error")).chain(options.iter().cloned()).collect();
    serde_json::from_value(Value::Object(Map::from_iter([(name.to_string(), setting)]))).ok()
}

/// @param `keeps_options` - Whether the comment has no options, so the ones of the config stay.
fn set_rule(
    state: &mut ResolvedLinterState,
    rule: RuleEnum,
    config: RuleConfig,
    keeps_options: bool,
) {
    let mut rules = state.rules.to_vec();
    let known = rules.iter().position(|(other, _)| {
        other.name() == rule.name() && other.plugin_name() == rule.plugin_name()
    });
    match known {
        Some(index) if keeps_options => rules[index].1.severity = config.severity,
        Some(index) => rules[index] = (rule, config),
        None => rules.push((rule, config)),
    }
    rules.retain(|(_, config)| config.severity.is_warn_deny());
    state.react_compiler_env_options = Arc::new(ReactCompilerEnvOptions::from_rules(&rules));
    state.rules = Arc::from(rules);
}

/// `String(value)` in JavaScript.
fn to_text(value: &Value) -> Cow<'_, str> {
    match value {
        Value::String(text) => Cow::Borrowed(text),
        Value::Array(parts) => {
            let parts: Vec<Cow<str>> = parts
                .iter()
                .map(|part| if part.is_null() { Cow::Borrowed("") } else { to_text(part) })
                .collect();
            Cow::Owned(parts.join(","))
        }
        Value::Object(_) => Cow::Borrowed("[object Object]"),
        value => Cow::Owned(value.to_string()),
    }
}

/// A comment can name a rule of a JS plugin, and no recorded case has such a plugin.
#[cfg(any(test, feature = "eslint_parity_cases"))]
#[cfg_attr(test, test)]
pub(super) fn comment_sets_the_severity_of_the_js_plugin_rule_that_it_names() {
    // Arrange
    let mut plugins = ExternalPluginStore::new(true);
    let names = vec!["one".to_string(), "two".to_string()];
    plugins.register_plugin("plugin.js".into(), "custom".to_string(), 0, names);
    let [one, two] = ["one", "two"].map(|rule| plugins.lookup_rule_id("custom", rule).unwrap());
    let none = ExternalOptionsId::NONE;
    let mut state = ResolvedLinterState {
        rules: Arc::from([]),
        config: Arc::default(),
        external_rules: Arc::from([
            (one, none, AllowWarnDeny::Warn),
            (two, none, AllowWarnDeny::Warn),
        ]),
        react_compiler_env_options: Arc::default(),
    };

    // Act
    let result = InlineRule::new("custom/two".to_string(), json!("error")).apply(
        &mut state,
        &mut FxHashSet::default(),
        &plugins,
    );

    // Assert
    assert!(result.is_ok());
    assert_eq!(
        *state.external_rules,
        [(one, none, AllowWarnDeny::Warn), (two, none, AllowWarnDeny::Deny)]
    );
}

/// The report names the rule. What follows is the text of our own check of the options, which is not the one of
/// ESLint, so no recorded case can hold it.
#[cfg(any(test, feature = "eslint_parity_cases"))]
#[cfg_attr(test, test)]
pub(super) fn comment_with_options_that_the_rule_does_not_know_is_refused() {
    // Arrange
    let mut state = ResolvedLinterState {
        rules: Arc::from([]),
        config: Arc::default(),
        external_rules: Arc::from([]),
        react_compiler_env_options: Arc::default(),
    };

    // Act
    let result = InlineRule::new("yoda".to_string(), json!([2, "x"])).apply(
        &mut state,
        &mut FxHashSet::default(),
        &ExternalPluginStore::new(false),
    );

    // Assert
    let error = result.unwrap_err();
    assert!(
        error.message.starts_with("Inline configuration for rule \"yoda\" is invalid:\n\t"),
        "{}",
        error.message
    );
    assert!(state.rules.is_empty());
}
