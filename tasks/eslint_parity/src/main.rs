#![expect(clippy::print_stderr)]
//! Runs recorded ESLint cases through `oxc_linter`.
//!
//! `compare.mjs` starts it with one JSON case per line on stdin. It prints one JSON result per
//! line in the same order.

use std::{
    io::{self, BufRead, Write},
    panic::{AssertUnwindSafe, catch_unwind},
};

use rayon::prelude::*;
use serde_json::{Value, json};

use oxc_allocator::Allocator;
use oxc_linter::eslint_parity::{
    LINT_THREAD_STACK_SIZE,
    case::{Case, Outcome, RunsIn, halves_from_json, halves_to_json, lint, lint_typed, runs_in},
};
use oxc_parser::{ParseOptions, Source};
use oxc_semantic::SemanticBuilder;
use oxc_span::SourceType;

/// Typed cases per process. Each case is a TypeScript program of its own, so memory sets the limit.
const TYPED_BATCH: usize = 256;

fn main() {
    // A panic is a result to report, not noise to print once per case
    std::panic::set_hook(Box::new(|_| {}));
    let lines: Vec<String> = io::stdin().lock().lines().map_while(Result::ok).collect();
    if std::env::args().any(|argument| argument == "--parse-errors") {
        print_parse_errors(&lines);
        return;
    }
    // `check-not-supported.mjs` passes it, for a difference that comes from the library files
    let with_own_library = std::env::args().any(|argument| argument == "--own-library");
    rayon::ThreadPoolBuilder::new().stack_size(LINT_THREAD_STACK_SIZE).build_global().unwrap();
    let mut results: Vec<String> = lines
        .par_iter()
        .map(|line| {
            let case: Case = match serde_json::from_str(&halves_from_json(line)) {
                Ok(case) => case,
                Err(error) => {
                    eprintln!("unreadable case: {error}");
                    return "{\"config\":\"unreadable case\"}".to_string();
                }
            };
            // The type-aware linter uses every core on its own, so these run after the others
            if runs_in(&case) != RunsIn::RegularPass {
                return String::new();
            }
            let outcome = catch_unwind(AssertUnwindSafe(|| lint(&case))).unwrap_or_else(|panic| {
                let panic = panic
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| panic.downcast_ref::<&str>().map(ToString::to_string))
                    .unwrap_or_default();
                Outcome::Panic { panic }
            });
            serde_json::to_string(&outcome).unwrap()
        })
        .collect();
    for pass in [RunsIn::TypedPass, RunsIn::TypeAwareProcess] {
        let typed: Vec<(usize, Case)> = (0..lines.len())
            .filter(|index| results[*index].is_empty())
            .map(|index| (index, serde_json::from_str(&halves_from_json(&lines[index])).unwrap()))
            .filter(|(_, case)| runs_in(case) == pass)
            .collect();
        for batch in typed.chunks(TYPED_BATCH) {
            let cases: Vec<Case> = batch.iter().map(|(_, case)| case.clone()).collect();
            for ((index, _), outcome) in batch.iter().zip(lint_typed(&cases, with_own_library)) {
                results[*index] = serde_json::to_string(&outcome).unwrap();
            }
        }
    }
    let mut out = io::BufWriter::new(io::stdout().lock());
    for result in results {
        writeln!(out, "{}", halves_to_json(&result)).unwrap();
    }
}

/// Prints every error of the parser and the semantic check of Oxc for each program.
///
/// `early-errors.mjs` starts it with `--parse-errors`, to know which diagnostics a program reaches and
/// whether the parser stops in the middle of it. A line is `{"path", "code"}`.
fn print_parse_errors(lines: &[String]) {
    let mut out = io::BufWriter::new(io::stdout().lock());
    for line in lines {
        let program: Value = serde_json::from_str(line).expect("a program per line");
        let path = program["path"].as_str().expect("a path");
        let code = program["code"].as_str().expect("code");
        let guessed = SourceType::from_path(path).expect("a JavaScript or TypeScript path");
        // Oxlint reads a TypeScript file as a module, as `eslintParity` asks
        let source_type =
            if guessed.is_unambiguous() { guessed.with_module(true) } else { guessed };
        writeln!(out, "{}", errors_of(code, source_type)).unwrap();
    }
}

/// The errors of one reading of a program, parsed with the options of the linter.
fn errors_of(code: &str, source_type: SourceType) -> Value {
    let allocator = Allocator::default();
    let options = ParseOptions {
        parse_regular_expression: true,
        allow_return_outside_function: true,
        recover_like_typescript: source_type.is_typescript(),
        ..ParseOptions::default()
    };
    let parsed = Source::from_str(code, source_type, &allocator).parse_with_options(options);
    let mut messages: Vec<String> =
        parsed.diagnostics.iter().map(|error| error.message.to_string()).collect();
    if !parsed.fatal_error {
        let semantic = SemanticBuilder::new().with_check_syntax_error(true).build(&parsed.program);
        messages.extend(semantic.diagnostics.iter().map(|error| error.message.to_string()));
    }
    json!({ "stopped": parsed.fatal_error, "messages": messages })
}
