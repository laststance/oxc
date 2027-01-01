//! Cases of the ports of libraries in `utils/`, and what a port says for an input.
//!
//! The cases of the rules reach only a part of such a port. `tasks/eslint_parity/library-ports.mjs`
//! asks the real library about inputs, and writes `cases/utils/<port>.jsonl` with one
//! `{"input", "want"}` per line. A port describes an input here in the same words as the script
//! describes the answer of the library. This folder is no part of the mutation test.

mod accepted_errors;
mod broken_module;
mod code_path;
mod collation;
mod config_comment;
mod ecma_regex;
mod esquery;
mod import_default_name;
mod import_doc;
mod import_file;
mod import_groups;
mod is_glob;
mod js_date;
mod js_number;
mod js_text;
mod json_error;
mod matches_glob;
mod minimatch;
mod natural_compare;
mod node_ignore;
mod npm_client;
mod picomatch;
mod prettier_config;
mod prettier_format;
mod reference_tracker;
mod regexpp;
mod scope_manager;
mod static_value;
mod text_diff;

use std::{fmt::Write as _, fs, path::Path, rc::Rc, sync::Arc};

use serde::Deserialize;
use serde_json::Value;

use oxc_allocator::Allocator;
use oxc_parser::{ParseOptions, Source, config::RuntimeParserConfig};
use oxc_semantic::SemanticBuilder;
use oxc_span::SourceType;

use super::{LINT_THREAD_STACK_SIZE, find_rule, utils::node_path::HAS_CASE_SENSITIVE_FILES};
use crate::{
    AllowWarnDeny, ContextHost, LintOptions, ModuleRecord, Oxlintrc,
    config::LintConfig,
    context::{ContextSubHost, ContextSubHostOptions, LintContext},
};

#[derive(Deserialize)]
struct PortCase {
    input: Value,
    want: String,
    /// The library only says this on a file system that ignores the casing of names.
    #[serde(default)]
    ignores_casing: bool,
}

/// What the port `utils/<port>.rs` says about an input.
///
/// `eslint_parity_ports` calls it for `library-ports.mjs`.
///
/// # Panics
/// Panics for an unknown port or a broken input, and when the port itself panics.
pub fn describe(port: &str, input: &Value) -> String {
    match port {
        "accepted_errors" => accepted_errors::describe(input),
        "broken_module" => broken_module::describe(input),
        "code_path" => code_path::describe(input),
        "ecma_regex" => ecma_regex::describe(input),
        "esquery" => esquery::describe(input),
        // A file that Babel reads, next to the one that imports it
        "import_babel" => import_file::describe(input),
        "import_default_name" => import_default_name::describe(input),
        "import_doc" => import_doc::describe(input),
        "import_file" => import_file::describe(input),
        "import_groups" => import_groups::describe(input),
        "is_glob" => is_glob::describe(input),
        "js_date" => js_date::describe(input),
        "js_number" => js_number::describe(input),
        "js_text" => js_text::describe(input),
        "json_error" => json_error::describe(input),
        "matches_glob" => matches_glob::describe(input),
        "minimatch" => minimatch::describe(input),
        "natural_compare" => natural_compare::describe(input),
        "node_ignore" => node_ignore::describe(input),
        "collation" => collation::describe(input),
        "config_comment" => config_comment::describe(input),
        "npm_client" => npm_client::describe(input),
        "picomatch" => picomatch::describe(input),
        "prettier_config" => prettier_config::describe(input),
        "prettier_format" => prettier_format::describe(input),
        "reference_tracker" => reference_tracker::describe(input),
        "regexpp" => regexpp::describe(input),
        "scope_manager" => scope_manager::describe(input),
        "static_value" => static_value::describe(input),
        "text_diff" => text_diff::describe(input),
        _ => panic!("no port `{port}`"),
    }
}

/// Runs a describer with the context that a rule gets for the program.
///
/// @param `kind` - `script`, `module`, `commonjs`, `ts`, `jsx` or `tsx`.
/// @param `config` - `null`, or a config file with `settings`, `globals` or `env`.
///
/// @returns `None` if Oxc cannot parse the program.
fn with_context<T>(
    code: &str,
    kind: &str,
    config: &Value,
    describe: impl FnOnce(&LintContext) -> T,
) -> Option<T> {
    // Oxlint reads a file as a module first, also one without `import` and `export`
    let (path, source_type) = match kind {
        "ts" => ("file.ts", SourceType::ts().with_module(true)),
        "script" => ("file.js", SourceType::script()),
        "commonjs" => ("file.cjs", SourceType::cjs()),
        "jsx" => ("file.jsx", SourceType::jsx().with_module(true)),
        "tsx" => ("file.tsx", SourceType::tsx().with_module(true)),
        _ => ("file.mjs", SourceType::mjs()),
    };
    let allocator = Allocator::default();
    let parsed = Source::from_str(code, source_type, &allocator)
        .parse_with_config(ParseOptions::default(), RuntimeParserConfig::new(true));
    if parsed.diagnostics.iter().next().is_some() {
        return None;
    }
    let program = allocator.alloc(parsed.program);
    let semantic = SemanticBuilder::new_linter().build(program).semantic;
    let record = Arc::new(ModuleRecord::default());
    let options = ContextSubHostOptions {
        parser_tokens: parsed.tokens.into_boxed_slice(),
        ..ContextSubHostOptions::default()
    };
    let host = ContextSubHost::new(semantic, record, 0, options);
    let config = if config.is_null() {
        Arc::default()
    } else {
        let config = Oxlintrc::from_json_value(config).expect("a case has a valid config");
        Arc::new(LintConfig::from(config))
    };
    let host = ContextHost::new(path, vec![host], &allocator, LintOptions::default(), config);
    // A port can ask for tokens, so the rule is one that has them
    let rule = find_rule("eslint", "no-restricted-syntax", true).expect("the rule exists");
    Some(describe(&Rc::new(host).spawn(rule, AllowWarnDeny::Warn)))
}

/// Compares a port with each case of its file.
///
/// # Errors
/// Returns a text that shows the first line that differs.
///
/// # Panics
/// Panics if the file is missing or not valid.
pub fn check_port_cases(file: &Path) -> Result<(), String> {
    // A port can go as deep as its library, which takes the stack that the linter gives its threads
    std::thread::scope(|scope| {
        let thread = std::thread::Builder::new().stack_size(LINT_THREAD_STACK_SIZE);
        thread.spawn_scoped(scope, || compare_cases(file)).unwrap().join()
    })
    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

fn compare_cases(file: &Path) -> Result<(), String> {
    let port = file.file_stem().and_then(|stem| stem.to_str()).expect("a file has a name");
    let content = fs::read_to_string(file)
        .unwrap_or_else(|error| panic!("no recorded cases at {}: {error}", file.display()));
    let mut count = 0;
    for line in content.lines() {
        let case: PortCase = serde_json::from_str(line).unwrap();
        if case.ignores_casing && *HAS_CASE_SENSITIVE_FILES {
            continue;
        }
        let got = describe(port, &case.input);
        count += 1;
        if got != case.want {
            let mut difference = format!("{port} differs from its library for {}\n", case.input);
            let mut got = got.lines();
            for (index, want) in case.want.lines().enumerate() {
                let found = got.next().unwrap_or("nothing");
                if found != want {
                    let _ = writeln!(difference, "line {index}: want `{want}`, got `{found}`");
                    return Err(difference);
                }
            }
            let _ = writeln!(
                difference,
                "then `{}`, which is one line too much",
                got.next().unwrap_or("")
            );
            return Err(difference);
        }
    }
    assert!(count > 0, "{} has no cases", file.display());
    Ok(())
}

/// The unit test of a port calls it.
///
/// # Panics
/// Panics if the port differs from a case.
#[cfg(test)]
pub fn test(port: &str) {
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src/eslint_parity/cases/utils")
        .join(port)
        .with_extension("jsonl");
    if let Err(difference) = super::case::check_recorded_cases(&file, None) {
        panic!("{difference}");
    }
}
