//! Rules that report exactly what their ESLint original reports.
//!
//! They live apart from `crate::rules`, which stays identical to upstream. That way upstream
//! releases merge without conflicts, and a config written for `oxlint` keeps its behavior.
//!
//! A rule here is used in two cases:
//!
//! - Upstream has no rule of that name, and the config turns it on by its full name.
//! - The config sets `options.eslintParity`, which prefers these rules over the upstream ones.

use std::borrow::Cow;

use serde_json::Value;

use crate::{
    fixer::{Message, PossibleFixes},
    rule::RuleFlags,
    rules::{ESLINT_PARITY_RULES, RULES, RuleEnum},
};

mod accepted_errors;
#[cfg(any(test, feature = "eslint_parity_cases"))]
pub mod case;
mod disable_comments;
mod file_cache;
#[cfg(any(test, feature = "eslint_parity_cases"))]
pub mod port_cases;
#[cfg(any(test, feature = "eslint_parity_cases"))]
pub mod project_runs;
pub mod rules;
mod source_code;
#[cfg(test)]
mod tests;
pub(crate) mod utils;

/// Stack of each thread that lints.
///
/// Some originals walk the whole ESTree, and their ports do that by recursion. `a.b.c` with 5000 parts
/// needs more than the 2 MiB that Rayon gives a thread. The system only takes memory for what a
/// thread really uses.
pub const LINT_THREAD_STACK_SIZE: usize = 64 << 20;

pub use accepted_errors::is_accepted_by_typescript_eslint;
pub use disable_comments::DisableComments;
pub use file_cache::FileCache;
pub use source_code::SourceCode;
use utils::js_text::{with_numbers_of_halves, without_halves};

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

/// Whether the rule runs in the pass with types instead of the regular one.
///
/// `naming-convention` only reads types if its options ask for them. Without such options it also
/// has to work in files that no `tsconfig.json` includes. Both passes and the CLI call this, and
/// `website_linter` marks the rule on the site.
pub fn needs_types(rule: &RuleEnum) -> bool {
    rule.flags().contains(RuleFlags::NEEDS_TYPES)
        && !matches!(
            rule,
            RuleEnum::EslintParityTypescriptNamingConvention(rule) if !rule.needs_types()
        )
}

/// Whether the rule has to know the whole project before it can report something in a file.
///
/// `type_aware.rs` runs these after all other rules, and only on files with a report.
pub fn needs_project(rule: &RuleEnum) -> bool {
    matches!(rule, RuleEnum::EslintParityLaststanceReactNextNoSingleUseHookFile(_))
}

/// Whether the rule calls `LintContext::mark_variable_as_used`.
///
/// The linter runs these before all others, because `no-unused-vars` reads the marks. ESLint gets the
/// same order by reporting unused variables at the end of the file.
pub fn marks_variables(rule: &RuleEnum) -> bool {
    rule.is_eslint_parity()
        && rule.plugin_name() == "react"
        && matches!(rule.name(), "jsx-uses-react" | "jsx-uses-vars")
}

/// Finds the ESLint parity version of an upstream rule, if there is one.
///
/// Categories and CLI filters only know upstream rules, so the config loader swaps their picks.
pub fn parity_version(rule: &RuleEnum) -> Option<&'static RuleEnum> {
    let parity = find_rule(rule.plugin_name(), rule.name(), true)?;
    (parity != rule).then_some(parity)
}

/// Writes half an emoji as its number, such as `\ud83d`, in all texts of a report, and as U+FFFD in its
/// fixes, as Node.js does when ESLint writes the file.
///
/// UTF-8 cannot hold half an emoji. A rule that quotes a string of the program has one of the characters
/// of `utils/js_text.rs` there. `LintContext` calls this for each parity rule.
pub fn show_halves(message: &mut Message) {
    let show = |text: &mut Cow<'static, str>| {
        if let Cow::Owned(shown) = with_numbers_of_halves(text) {
            *text = Cow::Owned(shown);
        }
    };
    show(&mut message.error.message);
    if let Some(help) = &mut message.error.help {
        show(help);
    }
    let fixes = match &mut message.fixes {
        PossibleFixes::None => return,
        PossibleFixes::Single(fix) => std::slice::from_mut(fix),
        PossibleFixes::Multiple(fixes) => fixes.as_mut_slice(),
    };
    for fix in fixes {
        if let Cow::Owned(written) = without_halves(&fix.content) {
            fix.content = Cow::Owned(written);
        }
        if let Some(message) = &mut fix.message {
            show(message);
        }
    }
}

/// Reads numbers like JavaScript, where `1.0` and `1e0` are `1`.
///
/// `serde_json` keeps them apart, so an option that counts something would refuse them. The config
/// loader calls this for the options of each parity rule.
pub fn read_numbers_like_javascript(options: &mut Value) {
    match options {
        Value::Array(items) => items.iter_mut().for_each(read_numbers_like_javascript),
        Value::Object(entries) => entries.values_mut().for_each(read_numbers_like_javascript),
        Value::Number(number) if number.is_f64() => {
            // Rust writes `1.0` as `1`, and nothing but a whole number fits into `i64`
            if let Some(whole) = number.as_f64().and_then(|it| it.to_string().parse::<i64>().ok()) {
                *number = whole.into();
            }
        }
        _ => {}
    }
}
