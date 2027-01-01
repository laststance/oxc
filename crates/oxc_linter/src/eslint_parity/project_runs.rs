//! Tests that lint a small project on disk, as the CLI and the language server do.
//!
//! The recorded cases call the rules with types without `LintRunner`, so they never run what `type_aware.rs`
//! does before and after the rules. `cargo test` runs each function here as a test. The mutation test cannot
//! start those, so `eslint_parity_mutant_cases` and `tests/recorded_cases.rs` call [`PROJECT_RUNS`].
//!
//! ESLint 10 with typescript-eslint 8 and `projectService: true` gave the expected places and messages, for
//! the same files and rules. A test says so if something in it comes from elsewhere.

use std::{ffi::OsStr, path::PathBuf, sync::Arc, sync::mpsc};

use cow_utils::CowUtils;
use rayon::ThreadPoolBuilder;
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::{Value, json};

use oxc_diagnostics::{DiagnosticService, Error, reporter::Info};

use super::{
    LINT_THREAD_STACK_SIZE,
    case::{MemoryFileSystem, read_config},
    inline_config::InlineRule,
};
use crate::{
    AllowWarnDeny, ConfigStore, ExternalOptionsId, ExternalPluginStore, LintOptions, LintRunner,
    LintServiceOptions, Linter, config::ResolvedLinterState, create_unused_directives_messages,
    suppression::DiffManager,
};

/// Every test of this file. The compiler warns about one that is missing here, because nothing calls it
/// outside of `cargo test`.
pub const PROJECT_RUNS: &[fn()] = &[
    report_has_its_file_and_place_with_one_thread_and_with_several,
    comment_that_hides_a_report_counts_as_used,
    comment_hides_nothing_if_the_config_turns_comments_off,
    editor_gets_the_reports_of_the_text_that_it_shows,
    file_without_a_tsconfig_gets_reports_on_disk_and_in_the_editor,
    await_at_the_top_of_a_file_waits_where_typescript_sees_a_module,
    name_at_the_top_of_a_cjs_file_is_global,
    file_that_eslint_cannot_parse_gets_only_the_syntax_error,
    types_in_a_js_file_do_not_stop_the_rules_that_read_types,
    code_that_only_tsc_refuses_does_not_stop_the_rules,
    rule_for_the_whole_project_reports_only_the_hook_with_one_user,
    tsconfig_says_nothing_about_jsx_if_the_config_names_no_project,
    comment_sets_the_severity_of_the_js_plugin_rule_that_it_names,
    comment_with_options_that_the_rule_does_not_know_is_refused,
    comment_turns_off_only_the_rule_that_it_names,
];

const STRICT: &str = r#"{ "compilerOptions": { "strict": true, "target": "esnext", "module": "esnext", "types": [] } }"#;

/// Writes files to a new folder. The settings of the import plugins keep answers per working folder,
/// so two folders never share one.
pub(super) fn write_project(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let folder = std::env::temp_dir().join(format!("{name}-{}", std::process::id()));
    for (path, text) in files {
        let path = folder.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    folder
}

/// Files in a new folder, with the config that lints them. The folder goes away with the value.
struct Project {
    folder: PathBuf,
    config: Value,
}

impl Project {
    /// @param `name` - Part of the name of the folder. Tests run at the same time, so each has its own.
    /// @param `rules` - `rules` of the config.
    fn new(name: &str, files: &[(&str, &str)], rules: &Value) -> Self {
        let config = json!({
            "plugins": ["typescript", "@laststance/react-next", "@eslint-react"],
            "categories": {},
            "options": { "eslintParity": true },
            "rules": rules,
        });
        Self { folder: write_project(name, files), config }
    }

    fn runner(&self) -> LintRunner {
        let Ok((config, plugins)) = read_config(&self.config) else { panic!("a wrong config") };
        let config = ConfigStore::new(config, FxHashMap::default(), plugins);
        let linter = Linter::new(LintOptions::default(), config, None);
        LintRunner::builder(LintServiceOptions::new(self.folder.clone()), linter)
            .with_type_aware(true)
            .build()
            .unwrap()
    }

    /// Lints files as `oxlint --report-unused-disable-directives --threads=<threads>` does.
    ///
    /// @returns `<file>:<line>:<column> <message>` for each report.
    fn lint(&self, files: &[&str], threads: usize) -> Vec<String> {
        let paths: Vec<Arc<OsStr>> =
            files.iter().map(|file| Arc::from(self.folder.join(file).as_os_str())).collect();
        let (sender, receiver) = mpsc::channel();
        let no_suppressions = Arc::new(DiffManager::new(Arc::default(), false, true, false));
        let pool = ThreadPoolBuilder::new()
            .num_threads(threads)
            .stack_size(LINT_THREAD_STACK_SIZE)
            .build()
            .unwrap();
        pool.install(|| {
            self.runner()
                .lint_files::<false>(&paths, sender.clone(), &no_suppressions, None)
                .unwrap()
                .report_unused_directives(Some(AllowWarnDeny::Warn), &sender);
        });
        drop(sender);
        describe(receiver.iter().flatten())
    }

    /// Lints a text that is not saved, as the language server does with `unusedDisableDirectives`.
    ///
    /// @returns The same as [`Self::lint`].
    fn lint_in_editor(&self, file: &str, text: &str) -> Vec<String> {
        let path = self.folder.join(file);
        let editor = MemoryFileSystem(FxHashMap::from_iter([(path.clone(), text)]));
        let runner = self.runner();
        let mut messages = runner.run_source(&[Arc::from(path.as_os_str())], &editor).unwrap();
        if let Some(comments) = runner.directives_coordinator().take(&path) {
            messages.extend(create_unused_directives_messages(
                &comments,
                AllowWarnDeny::Warn,
                None,
            ));
        }
        let reports = messages.into_iter().map(Into::into).collect();
        describe(DiagnosticService::wrap_diagnostics(&self.folder, path, text, reports))
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// The regular pass and the one with types report at the same time, so the reports get a fixed order here.
fn describe(reports: impl IntoIterator<Item = Error>) -> Vec<String> {
    let mut reports: Vec<_> = reports.into_iter().map(|report| Info::new(&report)).collect();
    reports.sort_by(|a, b| (&a.filename, &a.start).cmp(&(&b.filename, &b.start)));
    reports
        .into_iter()
        .map(|Info { filename, start, message, .. }| {
            format!("{filename}:{}:{} {message}", start.line, start.column)
        })
        .collect()
}

#[cfg_attr(test, test)]
fn report_has_its_file_and_place_with_one_thread_and_with_several() {
    // Arrange
    let project = Project::new(
        "several-files",
        &[
            ("tsconfig.json", STRICT),
            ("main.ts", "import { names } from './packages/app/src/names';\ndelete names[0];\n"),
            ("packages/app/tsconfig.json", STRICT),
            (
                "packages/app/src/names.ts",
                "export const names = ['a'];\n\nif (names) delete names[0];\n",
            ),
            ("packages/app/src/clean.ts", "import { names } from './names';\nnames.length = 0;\n"),
        ],
        &json!({ "typescript/no-array-delete": "error" }),
    );
    let files = ["packages/app/src/clean.ts", "packages/app/src/names.ts", "main.ts"];

    // Act
    let with_one_thread = project.lint(&files, 1);
    let with_four_threads = project.lint(&files, 4);

    // Assert
    let expected = [
        "main.ts:2:1 Using the `delete` operator with an array expression is unsafe.",
        "packages/app/src/names.ts:3:12 Using the `delete` operator with an array expression is unsafe.",
    ];
    assert_eq!(with_one_thread, expected);
    assert_eq!(with_four_threads, expected);
}

/// `eslint --fix` and `oxlint --fix` delete an unused comment, and the report would come back.
#[cfg_attr(test, test)]
fn comment_that_hides_a_report_counts_as_used() {
    // Arrange
    let code = "const names = ['a'];
// eslint-disable-next-line @typescript-eslint/no-array-delete
delete names[0];
delete names[0]; // eslint-disable-line
delete names[0];
// eslint-disable-next-line @typescript-eslint/no-array-delete
names.length = 0;
export {};
";
    // ESLint does not know these, but they work the same way
    let for_oxlint = code.cow_replace("eslint-disable", "oxlint-disable");
    let project = Project::new(
        "used-comments",
        &[("tsconfig.json", STRICT), ("eslint.ts", code), ("oxlint.ts", &for_oxlint)],
        &json!({ "typescript/no-array-delete": "error" }),
    );

    // Act
    let reports = project.lint(&["eslint.ts", "oxlint.ts"], 2);

    // Assert
    // ESLint also names the rule of such a comment
    assert_eq!(
        reports,
        [
            "eslint.ts:5:1 Using the `delete` operator with an array expression is unsafe.",
            "eslint.ts:6:1 Unused eslint-disable directive (no problems were reported).",
            "oxlint.ts:5:1 Using the `delete` operator with an array expression is unsafe.",
            "oxlint.ts:6:1 Unused oxlint-disable directive (no problems were reported).",
        ]
    );
}

/// The option has the name `linterOptions.noInlineConfig` in ESLint.
#[cfg_attr(test, test)]
fn comment_hides_nothing_if_the_config_turns_comments_off() {
    // Arrange
    let code = "const names = ['a'];\ndelete names[0]; // eslint-disable-line\nexport {};\n";
    let mut project = Project::new(
        "comments-off",
        &[("tsconfig.json", STRICT), ("main.ts", code)],
        &json!({ "typescript/no-array-delete": "error" }),
    );
    project.config["options"]["respectEslintDisableDirectives"] = json!(false);

    // Act
    let reports = project.lint(&["main.ts"], 1);

    // Assert
    assert_eq!(
        reports,
        ["main.ts:2:1 Using the `delete` operator with an array expression is unsafe."]
    );
}

/// `ESLint.lintText` gave the expected report.
#[cfg_attr(test, test)]
fn editor_gets_the_reports_of_the_text_that_it_shows() {
    // Arrange
    let project = Project::new(
        "unsaved-text",
        &[
            ("tsconfig.json", STRICT),
            ("src/names.ts", "export const names = ['a'];\n"),
            ("src/main.ts", "import { names } from './names';\ndelete names[0];\n"),
        ],
        &json!({ "typescript/no-array-delete": "error" }),
    );
    let text = "import { names } from './names';
delete names[0]; // eslint-disable-line

delete names[0];
";

    // Act
    let reports = project.lint_in_editor("src/main.ts", text);

    // Assert
    assert_eq!(
        reports,
        ["src/main.ts:4:1 Using the `delete` operator with an array expression is unsafe."]
    );
}

/// typescript-eslint only lints such a file with `allowDefaultProject: ["*.ts"]`, which gave the expected report. TypeScript
/// looks for the package in the folder that the run started in.
#[cfg_attr(test, test)]
fn file_without_a_tsconfig_gets_reports_on_disk_and_in_the_editor() {
    // Arrange
    let code = "/// <reference types=\"names\" />\ndelete names[0];\n";
    let project = Project::new(
        "no-tsconfig",
        &[
            ("main.ts", code),
            ("node_modules/@types/names/index.d.ts", "declare const names: string[];\n"),
        ],
        &json!({ "typescript/no-array-delete": "error" }),
    );

    // Act
    let on_disk = project.lint(&["main.ts"], 1);
    let in_editor = project.lint_in_editor("main.ts", code);

    // Assert
    let expected = ["main.ts:2:1 Using the `delete` operator with an array expression is unsafe."];
    assert_eq!(on_disk, expected);
    assert_eq!(in_editor, expected);
}

/// In a script, `await (1)` calls a function with the name `await`.
#[cfg_attr(test, test)]
fn await_at_the_top_of_a_file_waits_where_typescript_sees_a_module() {
    // Arrange
    let project = Project::new(
        "script-or-module",
        &[
            ("tsconfig.json", STRICT),
            ("script.ts", "await (1);\n"),
            ("module.ts", "await (1);\nexport {};\n"),
            // TypeScript takes each file with this extension for a module
            ("module.cts", "await (1);\n"),
            (
                "forced/tsconfig.json",
                r#"{ "compilerOptions": { "module": "esnext", "moduleDetection": "force", "types": [] } }"#,
            ),
            ("forced/module.ts", "await (1);\n"),
        ],
        &json!({ "typescript/await-thenable": "error" }),
    );

    // Act
    let reports = project.lint(&["script.ts", "module.ts", "module.cts", "forced/module.ts"], 1);

    // Assert
    assert_eq!(
        reports,
        [
            r#"forced/module.ts:1:1 Unexpected `await` of a non-Promise (non-"Thenable") value."#,
            r#"module.cts:1:1 Unexpected `await` of a non-Promise (non-"Thenable") value."#,
            r#"module.ts:1:1 Unexpected `await` of a non-Promise (non-"Thenable") value."#,
        ]
    );
}

/// typescript-eslint puts no function around a CommonJS file, as the parser of ESLint does.
#[cfg_attr(test, test)]
fn name_at_the_top_of_a_cjs_file_is_global() {
    // Arrange
    let project = Project::new(
        "cjs-files",
        &[
            ("tsconfig.json", r#"{ "compilerOptions": { "allowJs": true, "types": [] } }"#),
            ("both.cjs", "const name = 'a';\n"),
            // Only a script can hold `with`
            ("script.cjs", "with (Math) {}\nconst name = 'a';\n"),
        ],
        &json!({
            "typescript/naming-convention": [
                "error",
                {
                    "selector": "variable",
                    "modifiers": ["global"],
                    "types": ["string"],
                    "format": ["UPPER_CASE"],
                },
            ],
        }),
    );

    // Act
    let reports = project.lint(&["both.cjs", "script.cjs"], 1);

    // Assert
    assert_eq!(
        reports,
        [
            "both.cjs:1:7 Variable name `name` must match one of the following formats: UPPER_CASE",
            "script.cjs:2:7 Variable name `name` must match one of the following formats: UPPER_CASE",
        ]
    );
}

/// ESLint reads the `.js` file with its own parser here, which has no types but refuses the file first. The
/// errors have the words and the places of Oxc.
#[cfg_attr(test, test)]
fn file_that_eslint_cannot_parse_gets_only_the_syntax_error() {
    // Arrange
    let project = Project::new(
        "syntax-errors",
        &[
            (
                "tsconfig.json",
                r#"{ "compilerOptions": { "allowJs": true, "strict": true, "types": [] } }"#,
            ),
            ("pattern.js", "const names = ['a'];\ndelete names[0];\n/(/;\n"),
            (
                "member.ts",
                "const names = ['a'];\ndelete names[0];\nclass A { default static {} }\n",
            ),
        ],
        &json!({ "typescript/no-array-delete": "error" }),
    );

    // Act
    let reports = project.lint(&["pattern.js", "member.ts"], 1);

    // Assert
    assert_eq!(
        reports,
        [
            "member.ts:3:11 Modifiers cannot appear here.",
            "pattern.js:3:2 Invalid regular expression: Unterminated capturing group",
        ]
    );
}

/// Only the parser of typescript-eslint reads such a file, and a rule that reads types needs that parser. The
/// regular pass still reports that it cannot parse the file.
#[cfg_attr(test, test)]
fn types_in_a_js_file_do_not_stop_the_rules_that_read_types() {
    // Arrange
    let project = Project::new(
        "types-in-js",
        &[
            (
                "tsconfig.json",
                r#"{ "compilerOptions": { "allowJs": true, "strict": true, "types": [] } }"#,
            ),
            ("types.js", "const names: string[] = ['a'];\ndelete names[0];\n"),
        ],
        &json!({ "typescript/no-array-delete": "error" }),
    );

    // Act
    let reports = project.lint(&["types.js"], 1);

    // Assert
    assert_eq!(
        reports.last().map(String::as_str),
        Some("types.js:2:1 Using the `delete` operator with an array expression is unsafe.")
    );
}

#[cfg_attr(test, test)]
fn code_that_only_tsc_refuses_does_not_stop_the_rules() {
    // Arrange
    let project = Project::new(
        "only-tsc-refuses",
        &[
            ("tsconfig.json", STRICT),
            (
                "main.ts",
                "const names = ['a'];\ndelete names[0];\nclass A { a() {} a() {} }\nexport {};\n",
            ),
        ],
        &json!({ "typescript/no-array-delete": "error" }),
    );

    // Act
    let reports = project.lint(&["main.ts"], 1);

    // Assert
    assert_eq!(
        reports,
        ["main.ts:2:1 Using the `delete` operator with an array expression is unsafe."]
    );
}

#[cfg_attr(test, test)]
fn rule_for_the_whole_project_reports_only_the_hook_with_one_user() {
    // Arrange
    let project = Project::new(
        "hook-files",
        &[
            ("package.json", r#"{ "private": true }"#),
            (
                "tsconfig.json",
                r#"{ "compilerOptions": { "jsx": "preserve", "module": "esnext", "types": [] } }"#,
            ),
            ("src/useCart.ts", "export function useCart() { return 1 }\n"),
            ("src/useUser.ts", "export function useUser() { return 1 }\n"),
            (
                "src/CartPanel.tsx",
                "import { useCart } from './useCart';
import { useUser } from './useUser';
export function CartPanel() { useCart(); useUser(); return null }
",
            ),
            (
                "src/UserPanel.tsx",
                "import { useUser } from './useUser';
export function UserPanel() { useUser(); return null }
",
            ),
        ],
        &json!({ "@laststance/react-next/no-single-use-hook-file": "error" }),
    );
    let files = ["src/useCart.ts", "src/useUser.ts", "src/CartPanel.tsx", "src/UserPanel.tsx"];

    // Act
    let with_one_thread = project.lint(&files, 1);
    let with_four_threads = project.lint(&files, 4);

    // Assert
    let expected = [
        r#"src/useCart.ts:1:17 Hook "useCart" is used only by component "CartPanel". Move its definition to module scope in "src/CartPanel.tsx" so its component-specific ownership is explicit."#,
    ];
    assert_eq!(with_one_thread, expected);
    assert_eq!(with_four_threads, expected);
}

/// The parser of typescript-eslint then does not look for the `tsconfig.json`, and the original takes the newer
/// kind of JSX.
#[cfg_attr(test, test)]
fn tsconfig_says_nothing_about_jsx_if_the_config_names_no_project() {
    // Arrange
    let project = Project::new(
        "jsx-without-a-project",
        &[
            ("tsconfig.json", r#"{ "compilerOptions": { "jsx": "react" } }"#),
            ("main.tsx", "const a = <b {...c} key=\"d\" />;\n"),
        ],
        &json!({ "@eslint-react/jsx-no-key-after-spread": "error" }),
    );

    // Act
    let reports = project.lint(&["main.tsx"], 1);

    // Assert
    assert_eq!(
        reports,
        [
            "main.tsx:1:21 Placing 'key' after spread props causes deoptimization when using the automatic JSX runtime. Put 'key' before any spread props."
        ]
    );
}

/// A comment can name a rule of a JS plugin, and no recorded case has such a plugin.
#[cfg_attr(test, test)]
fn comment_sets_the_severity_of_the_js_plugin_rule_that_it_names() {
    // Arrange
    let mut plugins = ExternalPluginStore::new(true);
    let names = vec!["one".to_string(), "two".to_string()];
    plugins.register_plugin("plugin.js".into(), "custom".to_string(), 0, names);
    let [one, two] = ["one", "two"].map(|rule| plugins.lookup_rule_id("custom", rule).unwrap());
    let none = ExternalOptionsId::NONE;
    let mut state = ResolvedLinterState {
        rules: Arc::from([]),
        config: Arc::default(),
        external_rules: Arc::from([
            (one, none, AllowWarnDeny::Warn),
            (two, none, AllowWarnDeny::Warn),
        ]),
        react_compiler_env_options: Arc::default(),
    };

    // Act
    let result = InlineRule::new("custom/two".to_string(), json!("error")).apply(
        &mut state,
        &mut FxHashSet::default(),
        &plugins,
    );

    // Assert
    assert!(result.is_ok());
    assert_eq!(
        *state.external_rules,
        [(one, none, AllowWarnDeny::Warn), (two, none, AllowWarnDeny::Deny)]
    );
}

#[cfg_attr(test, test)]
fn comment_turns_off_only_the_rule_that_it_names() {
    // Arrange
    let project = Project::new(
        "comment-turns-off",
        &[("main.js", "/* eslint no-empty: 0 */\ndebugger;\nif (a) {}\n")],
        &json!({ "no-debugger": "error", "no-empty": "error" }),
    );

    // Act
    let reports = project.lint(&["main.js"], 1);

    // Assert
    assert_eq!(reports, ["main.js:2:1 Unexpected 'debugger' statement."]);
}

/// The report names the rule. What follows is the text of our own check of the options, which is not the one of
/// ESLint, so no recorded case can hold it.
#[cfg_attr(test, test)]
fn comment_with_options_that_the_rule_does_not_know_is_refused() {
    // Arrange
    let mut state = ResolvedLinterState {
        rules: Arc::from([]),
        config: Arc::default(),
        external_rules: Arc::from([]),
        react_compiler_env_options: Arc::default(),
    };

    // Act
    let result = InlineRule::new("yoda".to_string(), json!([2, "x"])).apply(
        &mut state,
        &mut FxHashSet::default(),
        &ExternalPluginStore::new(false),
    );

    // Assert
    let error = result.unwrap_err();
    assert!(
        error.message.starts_with("Inline configuration for rule \"yoda\" is invalid:\n\t"),
        "{}",
        error.message
    );
    assert!(state.rules.is_empty());
}
