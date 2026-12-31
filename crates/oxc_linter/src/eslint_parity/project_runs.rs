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
use rustc_hash::FxHashMap;
use serde_json::{Value, json};

use oxc_diagnostics::{DiagnosticService, Error, reporter::Info};

use super::{
    LINT_THREAD_STACK_SIZE,
    case::{MemoryFileSystem, read_config},
};
use crate::{
    AllowWarnDeny, ConfigStore, LintOptions, LintRunner, LintServiceOptions, Linter,
    create_unused_directives_messages, suppression::DiffManager,
};

/// Every test of this file. The compiler warns about one that is missing here, because nothing calls it
/// outside of `cargo test`.
pub const PROJECT_RUNS: &[fn()] = &[
    comment_that_hides_a_report_counts_as_used,
    comment_hides_nothing_if_the_config_turns_comments_off,
    await_at_the_top_of_a_file_waits_where_typescript_sees_a_module,
    name_at_the_top_of_a_cjs_file_is_global,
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
            "plugins": ["typescript", "@laststance/react-next"],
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
