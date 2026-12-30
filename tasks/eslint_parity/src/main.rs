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

use oxc_linter::eslint_parity::case::{Case, Outcome, lint};

fn main() {
    // A panic is a result to report, not noise to print once per case
    std::panic::set_hook(Box::new(|_| {}));
    let lines: Vec<String> = io::stdin().lock().lines().map_while(Result::ok).collect();
    let results: Vec<String> = lines
        .par_iter()
        .map(|line| {
            let case: Case = match serde_json::from_str(line) {
                Ok(case) => case,
                Err(error) => {
                    eprintln!("unreadable case: {error}");
                    return "{\"config\":\"unreadable case\"}".to_string();
                }
            };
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
    let mut out = io::BufWriter::new(io::stdout().lock());
    for result in results {
        writeln!(out, "{result}").unwrap();
    }
}
