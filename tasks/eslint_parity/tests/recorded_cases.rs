//! Runs recorded cases against a dev build of `oxc_linter`.
//!
//! `cargo mutants` uses this instead of the unit tests, because it rebuilds five times faster.
//! `ESLINT_PARITY_RULE=eslint/no-debugger` limits it to one rule.

use std::{env, fs, path::Path};

use oxc_linter::eslint_parity::{case::check_recorded_cases, project_runs::PROJECT_RUNS};

#[test]
fn every_run_over_a_project_gives_what_its_original_reports() {
    for run in PROJECT_RUNS {
        run();
    }
}

#[test]
fn every_rule_reports_what_its_original_reports() {
    let cases = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../crates/oxc_linter/src/eslint_parity/cases");
    if let Ok(rule) = env::var("ESLINT_PARITY_RULE") {
        // `mutants.mjs` sets this if only the other test runs the code
        if rule == "project_runs" {
            return;
        }
        check_recorded_cases(&cases.join(format!("{rule}.jsonl")), None).unwrap();
        return;
    }
    for plugin in fs::read_dir(cases).unwrap() {
        for file in fs::read_dir(plugin.unwrap().path()).unwrap() {
            let file = file.unwrap().path();
            if let Err(differences) = check_recorded_cases(&file, None) {
                panic!("{}\n{differences}", file.display());
            }
        }
    }
}
