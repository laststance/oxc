//! Test entry point for ESLint parity rules.

use std::{fmt::Write as _, fs, path::Path};

use serde::Deserialize;

use super::case::{Case, Outcome, Report, lint};
use crate::rule::RuleMeta;

/// A recorded case with what the published ESLint original reported for it.
#[derive(Deserialize)]
struct RecordedCase {
    #[serde(flatten)]
    case: Case,
    expected: Vec<Report>,
}

/// Runs every recorded case of a rule and expects exactly what the original reports.
///
/// Every parity rule calls this from its own `#[test]`. Message, position, fix and suggestions
/// all have to match. The reports also go to a snapshot, so a change shows up in review.
///
/// `cases/<plugin>/<rule>.jsonl` holds the cases. `tasks/eslint_parity/write-cases.mjs` writes it
/// from the output of the original, so never edit an expected value by hand.
pub fn test_recorded_cases<R: RuleMeta>() {
    let folder = R::PLUGIN.trim_start_matches('@').replace(['/', '-'], "_");
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src/eslint_parity/cases")
        .join(&folder)
        .join(R::NAME)
        .with_extension("jsonl");
    let content = fs::read_to_string(&file)
        .unwrap_or_else(|error| panic!("no recorded cases at {}: {error}", file.display()));

    let mut failures = String::new();
    let mut snapshot = String::new();
    let (mut count, mut failed) = (0, 0);
    for line in content.lines() {
        let RecordedCase { mut case, expected } = serde_json::from_str(line).unwrap();
        case.eslint_parity = true;
        case.cwd = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/import");
        count += 1;
        let actual = match lint(&case) {
            Outcome::Reports { reports } => reports,
            other => {
                failed += 1;
                let _ = writeln!(failures, "{}\n  {other:?}\n", case.code);
                continue;
            }
        };
        if actual != expected {
            failed += 1;
            // The first few differences are enough to work on
            if failed <= 10 {
                let options = serde_json::to_string(&case.options).unwrap();
                let _ = writeln!(
                    failures,
                    "{}\n  options {options}\n  want {expected:#?}\n  got  {actual:#?}\n",
                    case.code
                );
            }
        }
        for Report { message, line, column, end_line, end_column, .. } in &actual {
            let _ = writeln!(snapshot, "{line}:{column}-{end_line}:{end_column} {message}");
        }
    }
    assert!(count > 0, "{} has no cases", file.display());
    assert!(failed == 0, "{failed} of {count} cases differ from the original:\n\n{failures}");

    let mut settings = insta::Settings::clone_current();
    settings.set_prepend_module_to_snapshot(false);
    settings.set_omit_expression(true);
    settings.set_snapshot_path("snapshots");
    settings.bind(|| insta::assert_snapshot!(format!("{folder}_{}", R::NAME), snapshot));
}
