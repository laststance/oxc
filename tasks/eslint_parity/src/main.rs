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

use oxc_linter::eslint_parity::case::{Case, Outcome, RunsIn, lint, lint_typed, runs_in};

/// Typed cases per process. Each case is a TypeScript program of its own, so memory sets the limit.
const TYPED_BATCH: usize = 256;

fn main() {
    // A panic is a result to report, not noise to print once per case
    std::panic::set_hook(Box::new(|_| {}));
    let lines: Vec<String> = io::stdin().lock().lines().map_while(Result::ok).collect();
    let mut results: Vec<String> = lines
        .par_iter()
        .map(|line| {
            let case: Case = match serde_json::from_str(line) {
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
            .map(|index| (index, serde_json::from_str(&lines[index]).unwrap()))
            .filter(|(_, case)| runs_in(case) == pass)
            .collect();
        for batch in typed.chunks(TYPED_BATCH) {
            let cases: Vec<Case> = batch.iter().map(|(_, case)| case.clone()).collect();
            for ((index, _), outcome) in batch.iter().zip(lint_typed(&cases)) {
                results[*index] = serde_json::to_string(&outcome).unwrap();
            }
        }
    }
    let mut out = io::BufWriter::new(io::stdout().lock());
    for result in results {
        writeln!(out, "{result}").unwrap();
    }
}
