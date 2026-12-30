//! Test entry point for ESLint parity rules.

use std::path::Path;

use super::case::check_recorded_cases;
use crate::rule::RuleMeta;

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
    let check = |alias| {
        check_recorded_cases(&file, alias).unwrap_or_else(|differences| panic!("{differences}"))
    };
    let reports = check(None);
    if let Some(alias) = R::ALIAS {
        assert_eq!(check(Some(alias)), reports, "`{alias}` must report what `{}` reports", R::NAME);
    }

    let mut settings = insta::Settings::clone_current();
    settings.set_prepend_module_to_snapshot(false);
    settings.set_omit_expression(true);
    settings.set_snapshot_path("snapshots");
    settings.bind(|| insta::assert_snapshot!(format!("{folder}_{}", R::NAME), reports));
}
