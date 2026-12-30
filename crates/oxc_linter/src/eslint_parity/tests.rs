//! Test entry point for ESLint parity rules.

use std::path::Path;

use super::case::{Case, Outcome, check_recorded_cases, lint};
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

/// Without the option, `await (x)` at the top of a file without imports is a call of `await`.
#[test]
fn eslint_parity_reads_a_file_without_imports_as_a_module() {
    // Arrange
    let mut case = Case {
        plugin: "eslint".to_string(),
        rule: "no-undef".to_string(),
        code: "await (0);".to_string(),
        options: vec![],
        settings: serde_json::Value::Null,
        globals: serde_json::Value::Null,
        env: serde_json::Value::Null,
        cwd: "/".into(),
        path: "file.ts".into(),
        typescript: false,
        script: false,
        typed: None,
        cross_module: false,
        eslint_parity: false,
    };
    let count = |case: &Case| match lint(case) {
        Outcome::Reports { reports } => reports.len(),
        other => panic!("{other:?}"),
    };

    // Act
    let without_the_option = count(&case);
    case.eslint_parity = true;
    let with_the_option = count(&case);
    // Oxc refuses `with` in every TypeScript file, so this part needs a JavaScript one
    case.path = "file.js".into();
    case.code = "with (0) {}".to_string();
    let code_that_only_a_script_allows = lint(&case);

    // Assert
    assert_eq!(without_the_option, 1);
    assert_eq!(with_the_option, 0);
    assert!(
        matches!(code_that_only_a_script_allows, Outcome::Reports { .. }),
        "{code_that_only_a_script_allows:?}"
    );
}
