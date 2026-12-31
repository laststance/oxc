//! Test entry point for ESLint parity rules.

use cow_utils::CowUtils;

use std::path::Path;

use super::{
    LINT_THREAD_STACK_SIZE,
    case::{Case, Outcome, check_recorded_cases, lint},
};
use crate::rule::RuleMeta;

/// Runs every recorded case of a rule and expects exactly what the original reports.
///
/// Every parity rule calls this from its own `#[test]`. Message, position, fix and suggestions
/// all have to match. The reports also go to a snapshot, so a change shows up in review.
///
/// `cases/<plugin>/<rule>.jsonl` holds the cases. `tasks/eslint_parity/write-cases.mjs` writes it
/// from the output of the original, so never edit an expected value by hand.
pub fn test_recorded_cases<R: RuleMeta>() {
    // Every rule is a variant of `RuleEnum`, so one large rule would make all of them larger
    assert!(size_of::<R>() <= 8, "put the options of `{}` in a `Box`", R::NAME);
    let folder = R::PLUGIN.trim_start_matches('@').cow_replace(&['/', '-'][..], "_").into_owned();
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

/// A case that a test only has to give its rule, file name and code.
fn case(plugin: &str, rule: &str, path: &str, code: &str) -> Case {
    Case {
        plugin: plugin.to_string(),
        rule: rule.to_string(),
        also: vec![],
        only_own_reports: false,
        code: code.to_string(),
        options: vec![],
        settings: serde_json::Value::Null,
        globals: serde_json::Value::Null,
        env: serde_json::Value::Null,
        cwd: "/".into(),
        path: path.into(),
        typescript: false,
        script: false,
        typed: None,
        files: None,
        ignores_casing: false,
        cross_module: false,
        eslint_parity: true,
    }
}

fn count_reports(case: &Case) -> usize {
    match lint(case) {
        Outcome::Reports { reports } => reports.len(),
        other => panic!("{other:?}"),
    }
}

/// Without the option, `await (x)` at the top of a file without imports is a call of `await`.
#[test]
fn eslint_parity_reads_a_file_without_imports_as_a_module() {
    // Arrange
    let with_the_option = case("eslint", "no-undef", "file.ts", "await (0);");
    let without_the_option = Case { eslint_parity: false, ..with_the_option.clone() };
    // Oxc refuses `with` in every TypeScript file, so this part needs a JavaScript one
    let only_valid_as_a_script = case("eslint", "no-debugger", "file.js", "with (0) { debugger }");

    // Act, Assert
    assert_eq!(count_reports(&without_the_option), 1);
    assert_eq!(count_reports(&with_the_option), 0);
    assert_eq!(count_reports(&only_valid_as_a_script), 1);
}

/// ESLint hides a report if it starts in a disabled part. Oxlint also hides one that reaches it.
#[test]
fn eslint_parity_rule_reports_code_that_starts_before_a_disable_comment() {
    // Arrange
    let starts_before =
        case("eslint", "rest-spread-spacing", "file.js", "f(... /* eslint-disable */ a);");
    let starts_after =
        case("eslint", "rest-spread-spacing", "file.js", "/* eslint-disable */ f(... a);");

    // Act, Assert
    assert_eq!(count_reports(&starts_before), 1);
    assert_eq!(count_reports(&starts_after), 0);
}

/// The two plugins have rules of the same name, and a comment names one of them.
#[test]
fn disable_comment_for_import_leaves_the_report_of_import_x_alone() {
    // Arrange
    let code = "// eslint-disable-next-line import/dynamic-import-chunkname\nimport('a');";
    let import = case("import", "dynamic-import-chunkname", "file.js", code);
    let import_x = case("import-x", "dynamic-import-chunkname", "file.js", code);

    // Act, Assert
    assert_eq!(count_reports(&import), 0);
    assert_eq!(count_reports(&import_x), 1);
}

#[test]
fn disable_comment_for_import_x_leaves_the_report_of_import_alone() {
    // Arrange
    let code = "import('a'); // eslint-disable-line import-x/dynamic-import-chunkname";
    let import = case("import", "dynamic-import-chunkname", "file.js", code);
    let import_x = case("import-x", "dynamic-import-chunkname", "file.js", code);

    // Act, Assert
    assert_eq!(count_reports(&import), 1);
    assert_eq!(count_reports(&import_x), 0);
}

/// The recursion of such a rule took more than the usual stack, which ends the whole process.
#[test]
fn a_very_long_member_chain_does_not_overflow_the_stack() {
    // Arrange
    let code = format!("const value = props{};", ".a".repeat(5000));
    let long_chain = case("eslint", "indent", "file.js", &code);

    // Act
    let reports = std::thread::Builder::new()
        .stack_size(LINT_THREAD_STACK_SIZE)
        .spawn(move || count_reports(&long_chain))
        .unwrap()
        .join()
        .unwrap();

    // Assert
    assert_eq!(reports, 0);
}

/// ESLint's `no-unused-vars` skips a variable that another rule marked as used.
#[test]
fn eslint_parity_rule_that_marks_a_variable_silences_no_unused_vars() {
    // Arrange
    let code = "var React, Unused; var App = () => <App />;";
    let without_the_marking_rules = case("eslint", "no-unused-vars", "file.jsx", code);
    let with_them = Case {
        plugin: "react".to_string(),
        rule: "jsx-uses-react".to_string(),
        also: vec!["react/jsx-uses-vars".to_string(), "no-unused-vars".to_string()],
        ..without_the_marking_rules.clone()
    };

    // ESLint marks the name that the class body has of its own, so the class stays unused
    let used_only_by_itself = Case {
        code: "class Own { render() { return <Own />; } }".to_string(),
        ..with_them.clone()
    };

    // Act, Assert
    assert_eq!(count_reports(&without_the_marking_rules), 3);
    assert_eq!(count_reports(&with_them), 1);
    assert_eq!(count_reports(&used_only_by_itself), 1);
}

/// Writes files to a new folder. The settings of the import plugins keep answers per working folder,
/// so two folders never share one.
fn write_project(name: &str, files: &[(&str, &str)]) -> std::path::PathBuf {
    let folder = std::env::temp_dir().join(format!("{name}-{}", std::process::id()));
    for (path, text) in files {
        let path = folder.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    folder
}

/// Oxlint lints files in several threads, so their order changes from run to run. A file must not
/// get the answer that another one was given before.
fn check_reports_in_both_orders(name: &str, files: &[(&str, &str)], cases: [(&Case, usize); 2]) {
    for (order, linted) in [("one-way", [0, 1]), ("other-way", [1, 0])] {
        let folder = write_project(&format!("{name}-{order}"), files);
        for (case, expected) in linted.map(|index| cases[index]) {
            let case = Case { cwd: folder.clone(), ..case.clone() };
            assert_eq!(count_reports(&case), expected, "{order}: {}", case.path.display());
        }
        std::fs::remove_dir_all(folder).unwrap();
    }
}

/// `eslint-plugin-import-x` looks for a package from the linted file if the importing file cannot
/// find it. Only `a` has the package, so only its import can miss the name.
#[test]
fn package_of_one_linted_file_is_unknown_to_the_other() {
    // Arrange
    let code = "import { value } from '../shared/index.js';";
    let files = [
        ("a/index.js", code),
        ("a/node_modules/dep/index.js", "export const other = 1;"),
        ("b/index.js", code),
        ("shared/index.js", "export { value } from 'dep';"),
    ];
    let has_package = case("import-x", "named", "a/index.js", code);
    let has_none = case("import-x", "named", "b/index.js", code);

    // Act, Assert
    check_reports_in_both_orders("package", &files, [(&has_package, 1), (&has_none, 0)]);
}

/// A CommonJS file has no group of its own in `import/no-cycle`, but the files that import it know
/// one for it.
#[test]
fn cycle_through_require_is_reported_whatever_file_comes_first() {
    // Arrange
    let common_js = "const { a } = require('./module');";
    let entry = "import { a } from './module';";
    let files = [
        ("common.js", common_js),
        ("entry.js", entry),
        ("module.js", "import './common'; export const a = 1;"),
    ];
    let options = vec![serde_json::json!({ "commonjs": true })];
    let closes_cycle =
        Case { options: options.clone(), ..case("import", "no-cycle", "common.js", common_js) };
    let only_imports = Case { options, ..case("import", "no-cycle", "entry.js", entry) };

    // Act, Assert
    check_reports_in_both_orders("cycle", &files, [(&closes_cycle, 1), (&only_imports, 0)]);
}

/// Each package of a repository can have resolvers of its own.
#[test]
fn resolver_that_one_package_installed_is_still_missing_in_the_other() {
    // Arrange
    let code = "import './index.js';";
    let files = [
        ("a/index.js", code),
        ("a/node_modules/eslint-import-resolver-custom/index.js", ""),
        ("b/index.js", code),
    ];
    let settings = serde_json::json!({ "import-x/resolver": "custom" });
    let installed = Case {
        settings: settings.clone(),
        ..case("import-x", "no-unresolved", "a/index.js", code)
    };
    let missing = Case { settings, ..case("import-x", "no-unresolved", "b/index.js", code) };

    // Act, Assert
    check_reports_in_both_orders("resolver", &files, [(&installed, 0), (&missing, 2)]);
}
