//! Rules that report exactly what their ESLint original reports.
//!
//! They live apart from `crate::rules`, which stays identical to upstream. That way upstream
//! releases merge without conflicts, and a config written for `oxlint` keeps its behavior.
//!
//! A rule here is used in two cases:
//!
//! - Upstream has no rule of that name, and the config turns it on by its full name.
//! - The config sets `options.eslintParity`, which prefers these rules over the upstream ones.

use crate::rules::{ESLINT_PARITY_RULES, RULES, RuleEnum};

#[cfg(any(test, feature = "eslint_parity_cases"))]
pub mod case;
mod file_cache;
pub mod rules;
mod source_code;
#[cfg(test)]
mod tests;
pub(crate) mod utils;

pub use file_cache::FileCache;
pub use source_code::SourceCode;

/// Finds the rule that a config entry means.
///
/// The config loader calls this for every entry in `rules`.
///
/// @param `eslint_parity` - Whether the config asks for the behavior of the ESLint original.
pub fn find_rule(
    plugin_name: &str,
    rule_name: &str,
    eslint_parity: bool,
) -> Option<&'static RuleEnum> {
    let find = |rules: &'static [RuleEnum]| {
        rules.iter().find(|rule| rule.name() == rule_name && rule.plugin_name() == plugin_name)
    };
    if eslint_parity {
        find(&ESLINT_PARITY_RULES).or_else(|| find(&RULES))
    } else {
        find(&RULES).or_else(|| find(&ESLINT_PARITY_RULES))
    }
}

/// Finds the rule that `import-x/<rule>` means.
///
/// `eslint-plugin-import` and `eslint-plugin-import-x` report different things under the same
/// name. Upstream has one version for both, which stays the first choice without `eslintParity`.
/// The config loader calls this, because upstream turns `import-x` into `import` when it reads a
/// config.
pub fn find_import_x_rule(rule_name: &str, eslint_parity: bool) -> Option<&'static RuleEnum> {
    let own = || find_rule("import-x", rule_name, true);
    let upstream =
        || RULES.iter().find(|rule| rule.name() == rule_name && rule.plugin_name() == "import");
    if eslint_parity { own().or_else(upstream) } else { upstream().or_else(own) }
}

/// Finds the ESLint parity version of an upstream rule, if there is one.
///
/// Categories and CLI filters only know upstream rules, so the config loader swaps their picks.
pub fn parity_version(rule: &RuleEnum) -> Option<&'static RuleEnum> {
    let parity = find_rule(rule.plugin_name(), rule.name(), true)?;
    (parity != rule).then_some(parity)
}
