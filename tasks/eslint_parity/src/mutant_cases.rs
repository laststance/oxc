//! Tells whether the recorded cases notice the mutant that `ESLINT_PARITY_MUTANT` turns on.
//!
//! `mutants.mjs` starts it once per mutant with the case files of the rules that run the changed code.
//! The name `project_runs` stands for the tests in `project_runs.rs`, which need no file. It stops at the
//! first file with a difference and exits with 1. An exit code of 0 means that no test noticed the mutant.

mod limit;

use std::{env, path::Path, process::exit};

use oxc_linter::eslint_parity::{case::check_recorded_cases, project_runs::PROJECT_RUNS};

fn main() {
    // A panic is one way to notice a mutant, so its text is of no use
    std::panic::set_hook(Box::new(|_| {}));
    for file in env::args().skip(1) {
        let is_equal = std::panic::catch_unwind(|| {
            if file == "project_runs" {
                for run in PROJECT_RUNS {
                    run();
                }
                return true;
            }
            check_recorded_cases(Path::new(&file), None).is_ok()
        });
        if !is_equal.unwrap_or(false) {
            exit(1);
        }
    }
}
