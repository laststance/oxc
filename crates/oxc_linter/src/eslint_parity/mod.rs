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
    utils::is_eslint_rule_adapted_to_typescript,
};

mod accepted_errors;
#[cfg(any(test, feature = "eslint_parity_cases"))]
pub mod case;
mod disable_comments;
mod file_cache;
mod inline_config;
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

/// Stack of each lint thread in a pool of this many threads.
///
/// With a limit from `ulimit -v`, or on 32 bits with many threads, [`LINT_THREAD_STACK_SIZE`] for each thread
/// would not fit, or leave no room for the files. The CLI and the language server call this before they start
/// the threads.
pub fn lint_thread_stack_size(threads: usize) -> usize {
    stack_size_within(address_space_limit().unwrap_or(usize::MAX), threads)
}

/// The stacks take a small part of the addresses, because the memory allocator takes far more for each thread.
/// None is smaller than the ones of Rayon, which upstream has.
fn stack_size_within(addresses: usize, threads: usize) -> usize {
    (addresses / 64 / threads.max(1)).clamp(2 << 20, LINT_THREAD_STACK_SIZE)
}

/// The limit that `ulimit -v` sets, in bytes. macOS and Windows have none.
fn address_space_limit() -> Option<usize> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let limits = std::fs::read_to_string("/proc/self/limits").ok()?;
    let line = limits.lines().find_map(|line| line.strip_prefix("Max address space"))?;
    // Without a limit it says `unlimited`
    line.split_whitespace().next()?.parse().ok()
}

pub use accepted_errors::{is_accepted_by_espree, is_accepted_by_typescript_eslint};
pub use disable_comments::DisableComments;
pub use file_cache::FileCache;
pub use inline_config::apply_config_comments;
pub use source_code::SourceCode;
use utils::js_text::without_halves;
pub(crate) use utils::scope_manager::parsed_ecma_version;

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

/// Finds the upstream rule that runs for a name in a config without `eslintParity`.
///
/// Upstream reads some names as a rule of another plugin. A name without any is one that only this
/// fork has. `website_linter rule-data` calls this for the list of added rules.
pub fn find_upstream_rule(plugin_name: &str, rule_name: &str) -> Option<&'static RuleEnum> {
    let plugin_name = match plugin_name {
        // A core rule has no plugin in a config, and then the first rule of that name runs
        "eslint" => return RULES.iter().find(|rule| rule.name() == rule_name),
        "import-x" => "import",
        "typescript" if is_eslint_rule_adapted_to_typescript(rule_name) => "eslint",
        name => name,
    };
    RULES.iter().find(|rule| rule.name() == rule_name && rule.plugin_name() == plugin_name)
}

/// Finds the rule that `import-x/<rule>` means.
///
/// `eslint-plugin-import` and `eslint-plugin-import-x` report different things under the same
/// name. Upstream has one version for both, which stays the first choice without `eslintParity`.
/// The config loader calls this, because upstream turns `import-x` into `import` when it reads a
/// config.
pub fn find_import_x_rule(rule_name: &str, eslint_parity: bool) -> Option<&'static RuleEnum> {
    let own = || find_rule("import-x", rule_name, true);
    let upstream = || find_upstream_rule("import-x", rule_name);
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

/// Replaces half an emoji with U+FFFD in all texts of a report, as Node.js does when it writes a text to a
/// terminal or a file.
///
/// UTF-8 cannot hold half an emoji. A rule that quotes a string of the program has one of the characters
/// of `utils/js_text.rs` there. `LintContext` calls this for each report of a parity rule. The builds that run
/// recorded cases leave it out, because they compare the half itself.
pub fn show_halves(message: &mut Message) {
    let fixes = match &mut message.fixes {
        PossibleFixes::None => &mut [],
        PossibleFixes::Single(fix) => std::slice::from_mut(fix),
        PossibleFixes::Multiple(fixes) => fixes.as_mut_slice(),
    };
    let of_fixes =
        fixes.iter_mut().flat_map(|fix| fix.message.iter_mut().chain([&mut fix.content]));
    let error = &mut *message.error;
    let of_error = std::iter::once(&mut error.message).chain(error.help.as_mut());
    for text in of_fixes.chain(of_error) {
        if let Cow::Owned(shown) = without_halves(text) {
            *text = Cow::Owned(shown);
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
