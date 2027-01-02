//! Test entry point for ESLint parity rules.

use cow_utils::CowUtils;
use rayon::prelude::*;

use rustc_hash::FxHashMap;
use std::{collections::BTreeSet, ffi::OsStr, path::Path, sync::Arc};

use oxc_allocator::Allocator;
use oxc_diagnostics::OxcDiagnostic;
use oxc_parser::Source;
use oxc_span::{SourceType, Span};

use super::{
    DisableComments, LINT_THREAD_STACK_SIZE,
    case::{Case, MemoryFileSystem, Outcome, RuleSet, check_recorded_cases, lint, read_config},
    project_runs::write_project,
    show_halves, stack_size_within,
    utils::js_text::from_units,
};
use crate::{
    ConfigStore, Fix, FixKind, LintOptions, LintPlugins, LintRunner, LintService,
    LintServiceOptions, Linter, Message, PossibleFixes,
    config::plugins::plugin_display_name,
    rule::RuleMeta,
    rules::{ESLINT_PARITY_RULES, RULES, RuleEnum},
    suppression::DiffManager,
};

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
    let folder = R::PLUGIN;
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src/eslint_parity/cases")
        .join(folder)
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

/// JavaScript has one kind of number. JSON text keeps `1.0`, so no recorded case can hold it.
#[test]
fn whole_number_with_a_fraction_of_zero_works_as_an_option() {
    // Arrange
    let code = "if (a) { if (b) { if (c) {} } }";
    let with_options = |options: &str| Case {
        options: serde_json::from_str(options).unwrap(),
        ..case("eslint", "max-depth", "file.js", code)
    };

    // Act
    let as_number = count_reports(&with_options("[2.0]"));
    let in_object = count_reports(&with_options(r#"[{ "max": 1e0 }]"#));
    let with_fraction = lint(&with_options("[1.5]"));

    // Assert
    assert_eq!(as_number, 1);
    assert_eq!(in_object, 2);
    assert!(matches!(with_fraction, Outcome::Config { .. }), "ESLint refuses 1.5 too");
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

/// ESLint has `sourceType: "commonjs"` for `.cjs` only. In a module, `await (0)` is no call, and nobody
/// declares `require`.
#[test]
fn eslint_parity_reads_a_cts_file_as_a_module() {
    // Arrange
    let code = "await (0); require('a');";

    // Act
    let outcome = lint(&case("eslint", "no-undef", "file.cts", code));

    // Assert
    let Outcome::Reports { reports } = outcome else { panic!("{outcome:?}") };
    let messages: Vec<&str> = reports.iter().map(|report| &*report.message).collect();
    assert_eq!(messages, ["'require' is not defined."]);
}

/// Upstream can ship a plugin that we have under another folder name. `find_rule` compares names, so it would
/// then miss one of the two versions, with a config that did not change.
#[test]
fn rules_of_one_plugin_have_one_plugin_name_here_and_upstream() {
    // Arrange
    let names = |rules: &[RuleEnum]| -> BTreeSet<&'static str> {
        rules.iter().map(RuleEnum::plugin_name).collect()
    };
    let upstream: FxHashMap<_, _> =
        names(&RULES).into_iter().map(|name| (LintPlugins::from_config_name(name), name)).collect();

    for name in names(&ESLINT_PARITY_RULES) {
        // Act
        let plugin = LintPlugins::from_config_name(name);

        // Assert
        assert!(plugin.is_some(), "no config can turn `{name}` on, `from_config_name` lacks it");
        // `find_import_x_rule` handles this one
        if name != "import-x" {
            let other = upstream.get(&plugin).copied().unwrap_or(name);
            assert_eq!(name, other, "give our folder the name of the upstream folder");
        }
    }
}

/// A config for ESLint can give a plugin any name, so a comment with an unknown one turns off every rule of that
/// name. With a plugin that we have, it means that plugin only.
#[test]
fn disable_comment_with_the_name_of_a_plugin_leaves_other_plugins_alone() {
    let plugins: BTreeSet<&str> = ESLINT_PARITY_RULES
        .iter()
        .map(RuleEnum::plugin_name)
        .filter(|it| *it != "eslint")
        .collect();
    for plugin in plugins {
        // Arrange
        let text = format!("/* eslint-disable {}/a-rule */", plugin_display_name(plugin));
        let allocator = Allocator::default();
        let program = Source::from_str(&text, SourceType::mjs(), &allocator).parse().program;

        // Act
        let comments = DisableComments::new(&text, &program.comments, true);

        // Assert
        let end = u32::try_from(text.len()).unwrap();
        assert!(comments.contains(plugin, "a-rule", end), "{text}");
        assert!(!comments.contains("vue", "a-rule", end), "`known_plugin` lacks `{plugin}`");
    }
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

/// ESLint does not read `oxlint-` comments, so no recorded case can hold one.
#[test]
fn oxlint_disable_comment_turns_off_only_the_rule_that_it_names() {
    // Arrange
    let count = |comment: &str| {
        let code = format!("require('a'); // oxlint-disable-line {comment}");
        count_reports(&case("import", "no-commonjs", "file.js", &code))
    };

    // Act, Assert
    assert_eq!(count("no-commonjs"), 0);
    assert_eq!(count("import/no-commonjs"), 0);
    assert_eq!(count("no-undef no-commonjs"), 0);
    assert_eq!(count("no-undef"), 1);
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

/// `ulimit -v 2000000` on 16 cores ended the process before it linted a file, where upstream starts.
#[test]
fn stacks_of_all_threads_fit_into_a_limited_address_space() {
    // Arrange
    let gigabyte = 1 << 30;

    // Act
    let sizes = [
        stack_size_within(usize::MAX, 64),
        stack_size_within(8 * gigabyte, 16),
        stack_size_within(2 * gigabyte, 16),
        stack_size_within(gigabyte, 16),
    ];

    // Assert
    assert_eq!(sizes, [64 << 20, 8 << 20, 2 << 20, 2 << 20]);
}

/// The type checker of the fork asks for an older `unicode-id-start` than upstream. The parser may not get that
/// one, or files that upstream lints end in an error. U+1C8A is new in Unicode 16, and U+A7D2 in 17.
#[test]
fn names_with_the_newest_letters_of_unicode_parse_as_in_upstream() {
    // Arrange
    let code = "var \u{1c8a} = 1; var \u{a7d2} = 2; debugger;";
    let new_letters = case("eslint", "no-debugger", "file.js", code);

    // Act
    let reports = count_reports(&new_letters);

    // Assert
    assert_eq!(reports, 1);
}

/// Every React rule needs the props that a component reads. Comparing each link of the chain with all others
/// took minutes. The original has the same problem, so no recorded case can hold this.
#[test]
fn react_rules_end_on_a_very_long_member_chain_of_props() {
    // Arrange
    let code = format!("function A(props) {{ return <p>{{props{}}}</p>; }}", ".a".repeat(3000));
    let long_chain = case("react", "button-has-type", "file.jsx", &code);
    let (done, is_done) = std::sync::mpsc::channel();

    // Act
    std::thread::Builder::new()
        .stack_size(LINT_THREAD_STACK_SIZE)
        .spawn(move || done.send(count_reports(&long_chain)))
        .unwrap();

    // Assert
    let reports = is_done.recv_timeout(std::time::Duration::from_secs(60));
    assert_eq!(reports.expect("the rule never ends"), 0);
}

/// Each rule here once did work for the whole file at each report, or at each property of one long line. All of
/// them together took over a minute, and now take about a second. The files have 4000 parts.
#[test]
fn rules_end_soon_on_a_file_that_repeats_one_thing_thousands_of_times() {
    // Arrange
    let file = |before: &str, part: fn(usize) -> String, after: &str| {
        format!("{before}{}{after}", (0..4000).map(part).collect::<String>())
    };
    let files = [
        ("react/no-unescaped-entities", file("<p>", |_| r#"it's "ok" "#.to_string(), "</p>;")),
        (
            "react/sort-prop-types",
            file("C.propTypes = {", |i| format!("p{}: a,", i * 7919 % 4001), "};"),
        ),
        ("react/jsx-sort-props", file("<p ", |i| format!("p{}='' ", i * 7919 % 4001), "/>;")),
        ("eslint/key-spacing", file("const { ", |i| format!("k{i}: a{i}, "), "} = b;")),
        ("eslint/no-fallthrough", file("switch (a) {", |i| format!("case {i}:\n"), "}")),
    ];
    let (done, is_done) = std::sync::mpsc::channel();

    // Act
    std::thread::spawn(move || {
        for (rule, code) in files {
            let config = serde_json::json!({
                "plugins": ["react"],
                "categories": { "correctness": "off" },
                "options": { "eslintParity": true },
                "rules": { rule: "error" },
            });
            let Ok((config, plugins)) = read_config(&config) else { panic!("{rule} exists") };
            let config = ConfigStore::new(config, FxHashMap::default(), plugins);
            let linter = Linter::new(LintOptions::default(), config, None);
            let service = LintService::new(linter, LintServiceOptions::new(Path::new("/")));
            let path = Path::new("/file.jsx");
            let files = MemoryFileSystem(FxHashMap::from_iter([(path.into(), &*code)]));
            let reports = service.run_source(&files, vec![Arc::from(path.as_os_str())]).len();
            done.send((rule, reports)).unwrap();
        }
    });

    // Assert
    let next = || is_done.recv_timeout(std::time::Duration::from_secs(20)).expect("a rule is slow");
    assert_eq!(next(), ("react/no-unescaped-entities", 12_000));
    assert_eq!(next(), ("react/sort-prop-types", 3992));
    assert_eq!(next(), ("react/jsx-sort-props", 3992));
    assert_eq!(next(), ("eslint/key-spacing", 0));
    assert_eq!(next(), ("eslint/no-fallthrough", 0));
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

/// JavaScript counts half an emoji as one character.
#[test]
fn eslint_parity_suggestion_removes_one_character_for_half_an_emoji() {
    // Arrange
    let code = r#"<a rel="&#55357;" />;"#;

    // Act
    let outcome = lint(&case("react", "no-invalid-html-attribute", "file.jsx", code));

    // Assert
    let Outcome::Reports { reports } = outcome else { panic!("{outcome:?}") };
    assert_eq!(reports[0].suggestions[0].fixed, r##"<a rel="#55357;" />;"##);
}

/// The original stops ESLint with an error on these programs, so no recorded case can hold them.
#[test]
fn children_prop_is_reported_without_a_suggestion_in_a_tag_that_ends_with_a_split_slash() {
    for code in [
        r#"<div inert children="anything"/ >"#,
        r#"<div children="a" / /* c */ >"#,
        r#"<div children="/>" / >"#,
        r#"<div title="/>" children="a" / >"#,
    ] {
        // Act
        let outcome = lint(&case("@eslint-react", "jsx-no-children-prop", "file.jsx", code));

        // Assert
        let Outcome::Reports { reports } = outcome else { panic!("{code}: {outcome:?}") };
        assert_eq!(reports.len(), 1, "{code}");
        assert_eq!(reports[0].message, "Do not pass 'children' as props.", "{code}");
        assert!(reports[0].suggestions.is_empty(), "{code}");
    }
}

/// Recorded cases compare the half itself. In a terminal and in a file, ESLint has U+FFFD for it, because
/// Node.js writes that.
#[test]
fn eslint_parity_report_has_the_replacement_character_for_half_an_emoji() {
    // Arrange
    let half = from_units([0xD800]);
    let fixes = ["first", "second"].map(|name| {
        Fix::new(format!("{half}{name}😀"), Span::new(0, 1)).with_message(format!("{name} {half}"))
    });
    let error = OxcDiagnostic::warn(format!("'{half}' is no name"));
    let mut message = Message::new(error, PossibleFixes::Multiple(fixes.to_vec()));

    // Act
    show_halves(&mut message);

    // Assert
    assert_eq!(message.error.message, "'\u{fffd}' is no name");
    let PossibleFixes::Multiple(fixes) = &message.fixes else { panic!("the fixes are gone") };
    assert_eq!(fixes[0].content, "\u{fffd}first😀");
    assert_eq!(fixes[1].content, "\u{fffd}second😀");
    assert_eq!(fixes[1].message.as_deref(), Some("second \u{fffd}"));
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

/// The parser of the linted file also reads the files that it imports. JavaScript stops at the type in
/// `b.ts`, so a JavaScript file sees no cycle there, but `a.ts` does.
#[test]
fn cycle_of_typescript_files_is_reported_when_a_javascript_file_comes_first() {
    // Arrange
    let script = "import { a } from './a';";
    let typescript = "import { b } from './b'; export const a = b;";
    let files = [
        ("a.ts", typescript),
        ("b.ts", "import { a } from './a'; export const b: number = a;"),
        ("script.js", script),
    ];
    let settings = serde_json::json!({
        "import/extensions": [".js", ".ts"],
        "import/resolver": { "node": { "extensions": [".js", ".ts"] } },
    });
    let closes_cycle =
        Case { settings: settings.clone(), ..case("import", "no-cycle", "a.ts", typescript) };
    let only_imports = Case { settings, ..case("import", "no-cycle", "script.js", script) };

    // Act, Assert
    check_reports_in_both_orders("parser", &files, [(&closes_cycle, 1), (&only_imports, 0)]);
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

/// TypeScript drops the byte order mark at the start of a file, so its places are three bytes too low
/// for the file. A fix at such a place would delete other code.
#[test]
fn fix_of_a_rule_with_types_changes_the_right_place_after_a_byte_order_mark() {
    // Arrange
    let files = [
        ("file.ts", "\u{feff}declare const s: string;\nexport const t = s as string;\n"),
        ("tsconfig.json", r#"{ "compilerOptions": { "strict": true } }"#),
    ];
    let folder = write_project("byte-order-mark", &files);
    let config = serde_json::json!({
        "plugins": ["typescript"],
        "categories": { "correctness": "off" },
        "options": { "eslintParity": true },
        "rules": { "typescript/no-unnecessary-type-assertion": "error" },
    });
    let Ok((config, plugins)) = read_config(&config) else { panic!("the config is valid") };
    let config = ConfigStore::new(config, FxHashMap::default(), plugins);
    let linter = Linter::new(LintOptions::default(), config, None).with_fix(FixKind::Fix);
    let runner = LintRunner::builder(LintServiceOptions::new(folder.clone()), linter)
        .with_type_aware(true)
        .with_fix_kind(FixKind::Fix)
        .build()
        .unwrap();
    let (sender, receiver) = std::sync::mpsc::channel();
    let no_suppressions = Arc::new(DiffManager::new(Arc::default(), false, true, false));

    // Act
    let file = Arc::from(folder.join("file.ts").as_os_str());
    runner.lint_files::<false>(&[file], sender, &no_suppressions, None).unwrap();

    // Assert
    assert_eq!(receiver.iter().count(), 0);
    let fixed = std::fs::read_to_string(folder.join("file.ts")).unwrap();
    assert_eq!(fixed, "\u{feff}declare const s: string;\nexport const t = s;\n");
    std::fs::remove_dir_all(folder).unwrap();
}

/// `--fix` applies the fixes of all rules in one pass, except the ones that touch another. The first rule
/// here deletes the end of the statement, which has no text without a `;`. ESLint counts that as a part of
/// the fix, so it leaves the body alone until the next pass.
#[test]
fn fixes_of_two_rules_for_one_type_do_not_run_together() {
    // Arrange
    let code = "export type A = /** c */ { [key: string]: number }";
    let folder = write_project("two-fixes", &[("file.ts", code)]);
    let config = serde_json::json!({
        "plugins": ["typescript"],
        "categories": { "correctness": "off" },
        "options": { "eslintParity": true },
        "rules": {
            "typescript/consistent-type-definitions": "error",
            "typescript/consistent-indexed-object-style": "error",
        },
    });
    let Ok((config, plugins)) = read_config(&config) else { panic!("the config is valid") };
    let config = ConfigStore::new(config, FxHashMap::default(), plugins);
    let linter = Linter::new(LintOptions::default(), config, None).with_fix(FixKind::Fix);
    let runner = LintRunner::builder(LintServiceOptions::new(folder.clone()), linter)
        .with_fix_kind(FixKind::Fix)
        .build()
        .unwrap();
    let (sender, _receiver) = std::sync::mpsc::channel();
    let no_suppressions = Arc::new(DiffManager::new(Arc::default(), false, true, false));

    // Act
    let file = Arc::from(folder.join("file.ts").as_os_str());
    runner.lint_files::<false>(&[file], sender, &no_suppressions, None).unwrap();

    // Assert, as one pass of ESLint gives it
    let fixed = std::fs::read_to_string(folder.join("file.ts")).unwrap();
    assert_eq!(fixed, "export interface A /** c */ { [key: string]: number }");
    std::fs::remove_dir_all(folder).unwrap();
}

/// The type checker is inside the package, so a config with `typeAware` asks for no other one. The one of
/// upstream is only needed for its own rules.
#[test]
fn config_with_types_but_no_rule_that_reads_them_starts_without_another_package() {
    // Arrange
    let folder = write_project("no-typed-rule", &[("file.ts", "debugger;\n")]);
    let config = serde_json::json!({
        "categories": { "correctness": "off" },
        "options": { "eslintParity": true },
        "rules": { "no-debugger": "error" },
    });
    let Ok((config, plugins)) = read_config(&config) else { panic!("the config is valid") };
    let config = ConfigStore::new(config, FxHashMap::default(), plugins);
    let linter = Linter::new(LintOptions::default(), config, None);

    // Act
    let runner = LintRunner::builder(LintServiceOptions::new(folder.clone()), linter)
        .with_type_aware(true)
        .build();

    // Assert
    assert_eq!(runner.err(), None);
    std::fs::remove_dir_all(folder).unwrap();
}

/// The original follows `T extends T` until its stack is full and ends the run, so no recorded case can hold this.
#[test]
fn restrict_plus_operands_ends_on_a_type_parameter_that_extends_itself() {
    // Arrange
    let files = [
        ("file.ts", "export function add<T extends T>(value: T) {\n  return value + 1;\n}\n"),
        ("tsconfig.json", "{}"),
    ];
    let folder = write_project("circular-type-parameter", &files);
    let config = serde_json::json!({
        "plugins": ["typescript"],
        "categories": { "correctness": "off" },
        "options": { "eslintParity": true },
        "rules": { "typescript/restrict-plus-operands": "error" },
    });
    let Ok((config, plugins)) = read_config(&config) else { panic!("the config is valid") };
    let config = ConfigStore::new(config, FxHashMap::default(), plugins);
    let linter = Linter::new(LintOptions::default(), config, None);
    let runner = LintRunner::builder(LintServiceOptions::new(folder.clone()), linter)
        .with_type_aware(true)
        .build()
        .unwrap();
    let (sender, receiver) = std::sync::mpsc::channel();
    let (done, is_done) = std::sync::mpsc::channel();
    let file = Arc::from(folder.join("file.ts").as_os_str());

    // Act
    std::thread::spawn(move || {
        let no_suppressions = Arc::new(DiffManager::new(Arc::default(), false, true, false));
        runner.lint_files::<false>(&[file], sender, &no_suppressions, None).unwrap();
        done.send(()).unwrap();
    });

    // Assert
    is_done.recv_timeout(std::time::Duration::from_secs(120)).expect("the rule never ends");
    assert_eq!(receiver.iter().count(), 0);
    std::fs::remove_dir_all(folder).unwrap();
}

/// The original stops ESLint with an error, because its edits for the uses and for the parameter overlap.
#[test]
fn unnecessary_type_parameter_that_names_itself_is_reported_without_a_suggestion() {
    // Arrange
    let code = "export function a<T extends T[]>(x: unknown) {}\nexport function b<T = T>() {}\n";
    let folder = write_project("own-constraint", &[("file.ts", code), ("tsconfig.json", "{}")]);
    let config = serde_json::json!({
        "plugins": ["typescript"],
        "categories": { "correctness": "off" },
        "options": { "eslintParity": true },
        "rules": { "typescript/no-unnecessary-type-parameters": "error" },
    });
    let Ok((config, plugins)) = read_config(&config) else { panic!("the config is valid") };
    let config = ConfigStore::new(config, FxHashMap::default(), plugins);
    let linter = Linter::new(LintOptions::default(), config, None).with_fix(FixKind::Suggestion);
    let runner = LintRunner::builder(LintServiceOptions::new(folder.clone()), linter)
        .with_type_aware(true)
        .with_fix_kind(FixKind::Suggestion)
        .build()
        .unwrap();
    let (sender, receiver) = std::sync::mpsc::channel();
    let no_suppressions = Arc::new(DiffManager::new(Arc::default(), false, true, false));

    // Act
    let file = Arc::from(folder.join("file.ts").as_os_str());
    runner.lint_files::<false>(&[file], sender, &no_suppressions, None).unwrap();

    // Assert
    assert_eq!(receiver.iter().flatten().count(), 2);
    assert_eq!(std::fs::read_to_string(folder.join("file.ts")).unwrap(), code);
    std::fs::remove_dir_all(folder).unwrap();
}

/// A recorded case lints one file, so it cannot show that a program visits all of its files. typescript-eslint refuses
/// a file that no `tsconfig.json` holds, so no case can show the options for those either.
#[test]
fn strict_boolean_expressions_reads_the_config_of_each_file_and_has_strict_options_without_one() {
    // Arrange
    let code = "declare const name: string | undefined;\nif (name) {}\nexport {};\n";
    let names: Vec<(String, String)> =
        (0..60).map(|index| (format!("loose/{index}.ts"), format!("strict/{index}.ts"))).collect();
    let mut files = vec![
        ("loose/tsconfig.json", r#"{ "compilerOptions": { "strict": false } }"#),
        ("strict/tsconfig.json", r#"{ "compilerOptions": { "strict": true } }"#),
        // Both ask for `../out/lib`, which nobody built. Only the second one may read the source instead
        (
            "built/tsconfig.json",
            r#"{
                "references": [{ "path": "../lib" }],
                "compilerOptions": { "disableSourceOfProjectReferenceRedirect": true }
            }"#,
        ),
        ("source/tsconfig.json", r#"{ "references": [{ "path": "../lib" }] }"#),
        (
            "lib/tsconfig.json",
            r#"{ "compilerOptions": { "composite": true, "outDir": "../out" } }"#,
        ),
        ("built/main.ts", "import { value } from '../out/lib';\nif (value) {}\n"),
        ("source/main.ts", "import { value } from '../out/lib';\nif (value) {}\n"),
        ("lib/lib.ts", "export const value = Math.random() > 1 ? String(1) : undefined;\n"),
        ("without/data.json", r#"{ "name": "a" }"#),
        ("without/script.js", "export const isOpen = Math.random() > 1;\nif (isOpen) {}\n"),
        (
            "without/node_modules/react/jsx-runtime.d.ts",
            "export namespace JSX { interface Element { key: string } interface IntrinsicElements { p: {} } }",
        ),
        // The rule reports `any`, so each name needs a type
        (
            "without/view.tsx",
            "import data from './data.json';
            import { isOpen } from './script.js';
            if (data.name && isOpen && Object.groupBy([1], String).a) {}
            if (<p />) {}",
        ),
        ("without/code.ts", code),
    ];
    for (loose, strict) in &names {
        files.extend([(loose.as_str(), code), (strict.as_str(), code)]);
    }
    let folder = write_project("config-of-each-file", &files);
    let config = serde_json::json!({
        "plugins": ["typescript"],
        "categories": { "correctness": "off" },
        "options": { "eslintParity": true },
        "rules": { "typescript/strict-boolean-expressions": "error" },
    });
    let Ok((config, plugins)) = read_config(&config) else { panic!("the config is valid") };
    let config = ConfigStore::new(config, FxHashMap::default(), plugins);
    let linter = Linter::new(LintOptions::default(), config, None);
    let runner = LintRunner::builder(LintServiceOptions::new(folder.clone()), linter)
        .with_type_aware(true)
        .build()
        .unwrap();
    let (sender, receiver) = std::sync::mpsc::channel();
    let no_suppressions = Arc::new(DiffManager::new(Arc::default(), false, true, false));
    let linted: Vec<Arc<OsStr>> = files
        .iter()
        .filter(|(name, _)| {
            Path::new(name).extension() != Some(OsStr::new("json"))
                && !name.contains("node_modules")
        })
        .map(|(name, _)| Arc::from(folder.join(name).as_os_str()))
        .collect();

    // Act
    runner.lint_files::<false>(&linted, sender, &no_suppressions, None).unwrap();

    // Assert
    let messages: Vec<String> = receiver.iter().flatten().map(|it| it.to_string()).collect();
    let count = |part: &str| messages.iter().filter(|message| message.contains(part)).count();
    assert_eq!(count("requires the `strictNullChecks` compiler option"), 60);
    assert_eq!(count("Unexpected nullable string value"), 62);
    assert_eq!(count("Unexpected object value"), 1);
    assert_eq!(count("Unexpected any value"), 1);
    assert_eq!(messages.len(), 124);
    std::fs::remove_dir_all(folder).unwrap();
}

/// Expected results are what ESLint reports with these rules on. The report of a variable that the
/// code assigns again points at the last assignment, so the place alone does not name the variable.
#[test]
fn marked_variables_count_as_used_wherever_no_unused_vars_reports() {
    // Arrange
    let marked = |plugin: &str, also: bool, code: &str, options: Vec<serde_json::Value>| Case {
        options,
        settings: serde_json::json!({ "react": { "pragma": "h" } }),
        also: if also {
            vec!["react/jsx-uses-react".to_string(), "react/jsx-uses-vars".to_string()]
        } else {
            vec![]
        },
        ..case(plugin, "no-unused-vars", "file.jsx", code)
    };
    let reports_ignored =
        || vec![serde_json::json!({ "varsIgnorePattern": "^h$", "reportUsedIgnorePattern": true })];
    let programs = [
        // Code, options, reports without the JSX rules, reports with them
        ("var h; h = load(); render(<div />);", vec![], 1, 0),
        // A parameter before a used one may stay unused
        ("function f(a, h) { return <div />; } f();", vec![], 2, 0),
        ("var h = load(); render(<div />);", reports_ignored(), 0, 1),
        ("import h, { a } from 'react'; render(<div />);", vec![], 2, 1),
    ];

    for plugin in ["eslint", "typescript"] {
        for (code, options, without, with) in &programs {
            // Act
            let without_marks = count_reports(&marked(plugin, false, code, options.clone()));
            let with_marks = count_reports(&marked(plugin, true, code, options.clone()));

            // Assert
            assert_eq!(without_marks, *without, "{plugin} without the JSX rules: {code}");
            assert_eq!(with_marks, *with, "{plugin} with the JSX rules: {code}");
        }
    }
}

/// Expected results are what ESLint reports. The TypeScript parser counts `React` as used in every file
/// with JSX, so there the JSX rules change nothing.
#[test]
fn react_counts_as_used_only_in_files_with_jsx() {
    // Arrange
    let reports_ignored = serde_json::json!({
        "varsIgnorePattern": "^React$",
        "reportUsedIgnorePattern": true,
    });
    let parameter = "export function f(a, React) { return <div />; }";
    let no_jsx = "import React from 'react';";
    let ignored = "var React; export default () => <div />;";
    let programs = [
        // Plugin, file, code, options, reports without the JSX rules, reports with them
        ("eslint", "file.jsx", parameter, vec![], 2, 0),
        ("eslint", "file.jsx", no_jsx, vec![], 1, 1),
        ("eslint", "file.jsx", ignored, vec![reports_ignored.clone()], 0, 1),
        ("typescript", "file.tsx", parameter, vec![], 0, 0),
        ("typescript", "file.tsx", no_jsx, vec![], 1, 1),
        ("typescript", "file.tsx", ignored, vec![reports_ignored], 1, 1),
    ];

    for (plugin, file, code, options, without, with) in programs {
        let without_marks = Case { options, ..case(plugin, "no-unused-vars", file, code) };
        let with_marks = Case {
            also: vec!["react/jsx-uses-react".to_string(), "react/jsx-uses-vars".to_string()],
            ..without_marks.clone()
        };

        // Act, Assert
        assert_eq!(
            count_reports(&without_marks),
            without,
            "{plugin} without the JSX rules: {code}"
        );
        assert_eq!(count_reports(&with_marks), with, "{plugin} with the JSX rules: {code}");
    }
}

/// Expected results are what ESLint reports. Other files can assign a global of a script, and ESLint
/// takes a marked one for such a global.
#[test]
fn marked_global_of_a_script_may_stay_let_in_prefer_const() {
    // Arrange
    let count = |script: bool, code: &str, also: Vec<String>| {
        count_reports(&Case { also, script, ..case("eslint", "prefer-const", "file.jsx", code) })
    };
    let jsx_rules = || vec!["react/jsx-uses-react".to_string(), "react/jsx-uses-vars".to_string()];
    let global = "let App = load(); render(<App />);";
    let in_block = "{ let App = load(); render(<App />); }";

    // Act, Assert
    assert_eq!(count(true, global, vec![]), 1);
    assert_eq!(count(true, global, jsx_rules()), 0);
    assert_eq!(count(true, in_block, jsx_rules()), 1);
    assert_eq!(count(false, global, jsx_rules()), 1);
}

/// ESLint skips an assignment that it reaches after another rule marked the variable as used.
#[test]
fn marked_variable_excuses_only_later_assignments_in_no_useless_assignment() {
    // Arrange
    let count = |code: &str, also: Vec<String>| {
        count_reports(&Case { also, ..case("eslint", "no-useless-assignment", "file.jsx", code) })
    };
    let marked_first =
        "function f() { let React = 1; g(<div />); React = 2; g(React); React = 3 } f();";

    // Act
    let without_marks = count(marked_first, vec![]);
    let with_marks = count(marked_first, vec!["react/jsx-uses-react".to_string()]);

    // Assert
    assert_eq!(without_marks, 2);
    assert_eq!(with_marks, 0);
}

/// The repository is public, and a path of one computer names the person who uses it. A case that
/// holds one also fails on every other computer.
///
/// The scripts write `/recorded-files` and `/tasks/eslint_parity/originals` for the folders of a
/// checkout, see `withoutCheckout` in `case-files.mjs`.
#[test]
fn no_committed_file_holds_a_path_of_one_computer() {
    // Arrange
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let folders = [
        "crates/oxc_linter/src/eslint_parity",
        "crates/oxc_linter/eslint_parity_files",
        "tasks/eslint_parity",
    ];
    // Home folders and temporary ones. A name has to follow, as it does not in this list
    let parents = [
        "/Users/",
        "/USERS/",
        "/home/",
        "/HOME/",
        "/private/tmp/",
        "/private/var/",
        "/var/folders/",
    ];
    // The originals make these names up in their own tests and documentation
    let invented_names = ["foo", "me", "user_name"];
    // A container has a short one such as `/root`, which is no name
    let own_home = std::env::home_dir().filter(|home| home.components().count() > 2);
    let own_home = own_home.map(|home| home.to_string_lossy().into_owned());

    let holds_path = |content: &str| {
        let names_a_folder = parents.iter().any(|parent| {
            content.match_indices(parent).any(|(at, _)| {
                let name = content[at + parent.len()..]
                    .split(|char: char| !char.is_alphanumeric() && !matches!(char, '-' | '_' | '.'))
                    .next()
                    .unwrap_or_default();
                !name.is_empty() && !invented_names.contains(&name)
            })
        });
        names_a_folder
            || own_home.as_ref().is_some_and(|home| {
                content.contains(home.as_str()) || content.contains(&*home.cow_to_uppercase())
            })
    };

    // Act
    // `.gitignore` leaves out the clones, the installed packages and `out/`
    let files: Vec<_> = folders
        .iter()
        .flat_map(|folder| {
            let mut files = ignore::WalkBuilder::new(repository.join(folder));
            // What a person ignores on their computer alone still counts
            files.hidden(false).git_global(false).git_exclude(false).build().flatten()
        })
        .filter(|entry| entry.file_type().is_some_and(|kind| !kind.is_dir()))
        .collect();
    let found: Vec<_> = files
        .par_iter()
        .filter(|entry| {
            let content = std::fs::read(entry.path()).unwrap_or_default();
            holds_path(&String::from_utf8_lossy(&content))
        })
        .map(|entry| entry.path().display().to_string())
        .collect();

    // Assert
    assert!(files.len() > 1000, "the folders hold the rules and their cases");
    assert!(found.is_empty(), "these files hold a path of one computer:\n{}", found.join("\n"));
}

/// `cargo fuzz` starts like this, and says nothing when the start itself panics.
#[test]
fn every_rule_takes_its_recorded_options_on_an_empty_file() {
    let run = || {
        let rules = RuleSet::every_parity_rule();
        for choice in [0, 1, 255] {
            rules.lint("file.js", "", choice);
            rules.lint("file.tsx", "", choice);
        }
    };
    let thread = std::thread::Builder::new().stack_size(LINT_THREAD_STACK_SIZE);
    thread.spawn(run).unwrap().join().unwrap();
}
