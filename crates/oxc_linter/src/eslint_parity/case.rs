//! Runs one recorded ESLint case through the linter.
//!
//! Every case goes through the real config loader, so options are parsed the same way as in a
//! user's `.oxlintrc.json`.

use std::{
    ffi::OsStr,
    fmt::Write as _,
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use oxc_allocator::Allocator;
use oxc_parser::Source;
use oxc_span::SourceType;

use crate::{
    ConfigStore, ConfigStoreBuilder, ExternalPluginStore, Fix, FixKind, LintOptions, LintService,
    LintServiceOptions, Linter, Message, Oxlintrc, PossibleFixes, RuntimeFileSystem,
};

/// One recorded case. `compare.mjs` adds `plugin` and `path` to what the recorder wrote.
#[derive(Debug, Clone, Deserialize)]
pub struct Case {
    pub plugin: String,
    pub rule: String,
    pub code: String,
    pub options: Vec<Value>,
    #[serde(default)]
    pub settings: Value,
    #[serde(default)]
    pub globals: Value,
    #[serde(default)]
    pub env: Value,
    /// Folder that relative paths and `tsconfig.json` lookups start from.
    #[serde(default)]
    pub cwd: PathBuf,
    pub path: PathBuf,
    /// The original read this file with its TypeScript parser, whatever the extension says.
    #[serde(default)]
    pub typescript: bool,
    /// The original read this file as a script, not as a module.
    #[serde(default)]
    pub script: bool,
    /// Rules that read other files need the module graph.
    #[serde(default)]
    pub cross_module: bool,
    /// Compare with the original instead of keeping upstream Oxlint behavior.
    #[serde(default)]
    pub eslint_parity: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub message: String,
    pub line: u32,
    pub column: u32,
    /// Zero if the original gives no end.
    #[serde(default)]
    pub end_line: u32,
    #[serde(default)]
    pub end_column: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixed: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub suggestions: Vec<Suggestion>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Suggestion {
    pub message: String,
    pub fixed: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum Outcome {
    Reports {
        reports: Vec<Report>,
    },
    /// The config was refused, for example because the rule does not exist.
    Config {
        config: String,
    },
    /// Oxc cannot parse the code.
    Fatal {
        fatal: String,
    },
    Panic {
        panic: String,
    },
}

/// Serves the case from memory and everything else from disk.
struct CaseFileSystem<'c> {
    pub path: &'c Path,
    pub code: &'c str,
    pub typescript: bool,
    pub module: bool,
}

impl RuntimeFileSystem for CaseFileSystem<'_> {
    fn read_source<'a>(
        &self,
        path: &Path,
        source_type: SourceType,
        allocator: &'a Allocator,
    ) -> io::Result<Source<'a>> {
        if path == self.path {
            let source_type = source_type.with_typescript(self.typescript);
            let source_type = source_type.with_module(self.module && source_type.is_unambiguous());
            return Ok(Source::from_str(self.code, source_type, allocator));
        }
        Source::read_from_file_with_source_type(path, source_type, allocator)
    }

    fn write_file(&self, _path: &Path, _content: &str) -> io::Result<()> {
        Err(io::Error::other("cases must not write files"))
    }
}

/// Converts byte offsets to the 1-based line and UTF-16 column that ESLint reports.
struct Positions<'c> {
    pub code: &'c str,
    line_starts: Vec<usize>,
}

impl<'c> Positions<'c> {
    fn new(code: &'c str) -> Self {
        let mut line_starts = vec![0];
        let mut chars = code.char_indices().peekable();
        while let Some((index, char)) = chars.next() {
            let is_break = match char {
                // `\r\n` counts as one line break
                '\r' => !matches!(chars.peek(), Some((_, '\n'))),
                '\n' | '\u{2028}' | '\u{2029}' => true,
                _ => false,
            };
            if is_break {
                line_starts.push(index + char.len_utf8());
            }
        }
        Self { code, line_starts }
    }

    fn at(&self, offset: u32) -> (u32, u32) {
        let offset = (offset as usize).min(self.code.len());
        let line = self.line_starts.partition_point(|start| *start <= offset) - 1;
        let column = self.code[self.line_starts[line]..offset].encode_utf16().count();
        (u32::try_from(line).unwrap() + 1, u32::try_from(column).unwrap() + 1)
    }
}

fn apply(code: &str, fix: &Fix) -> String {
    let (start, end) = (fix.span.start as usize, fix.span.end as usize);
    format!("{}{}{}", &code[..start], fix.content, &code[end..])
}

fn describe(code: &str, positions: &Positions<'_>, message: &Message) -> Report {
    let (line, column) = positions.at(message.span.start);
    let (end_line, end_column) = positions.at(message.span.end);
    let fixes: &[Fix] = match &message.fixes {
        PossibleFixes::None => &[],
        PossibleFixes::Single(fix) => std::slice::from_ref(fix),
        PossibleFixes::Multiple(fixes) => fixes,
    };
    let (suggestions, automatic): (Vec<&Fix>, Vec<&Fix>) =
        fixes.iter().partition(|fix| fix.kind.contains(FixKind::Suggestion));
    Report {
        message: message.error.message.to_string(),
        line,
        column,
        end_line,
        end_column,
        fixed: automatic.first().map(|fix| apply(code, fix)),
        suggestions: suggestions
            .into_iter()
            .map(|fix| Suggestion {
                message: fix.message.as_deref().unwrap_or_default().to_string(),
                fixed: apply(code, fix),
            })
            .collect(),
    }
}

/// Lints one case the way the `oxlint` binary would.
///
/// `tasks/eslint_parity` calls it for the comparison tables, and every parity rule's test calls
/// it for that rule's recorded cases.
pub fn lint(case: &Case) -> Outcome {
    // ESLint reads a file as a module unless told otherwise. Oxc guesses from `import` and
    // `export`, and without them takes `await (x)` for a call.
    if !case.script {
        let outcome = lint_as(case, true);
        // Some code only parses as a script, and the original's parser let it through
        if !matches!(outcome, Outcome::Fatal { .. }) {
            return outcome;
        }
    }
    lint_as(case, false)
}

/// Lints one case, reading an ambiguous file as a module if `module` says so.
fn lint_as(case: &Case, module: bool) -> Outcome {
    let mut rule = vec![json!("error")];
    rule.extend(case.options.iter().cloned());
    let mut config = json!({
        "plugins": [case.plugin],
        "categories": {},
        "rules": { format!("{}/{}", case.plugin, case.rule): rule },
    });
    for (key, value) in
        [("settings", &case.settings), ("globals", &case.globals), ("env", &case.env)]
    {
        // Most cases leave these empty, and `null` is not a valid config value
        if value.as_object().is_some_and(|map| !map.is_empty()) {
            config[key] = value.clone();
        }
    }
    if case.eslint_parity {
        config["options"] = json!({ "eslintParity": true });
    }
    let oxlintrc = match Oxlintrc::deserialize(config) {
        Ok(oxlintrc) => oxlintrc,
        Err(error) => return Outcome::Config { config: error.to_string() },
    };
    let mut plugins = ExternalPluginStore::default();
    let config = ConfigStoreBuilder::from_oxlintrc(true, oxlintrc, None, &mut plugins, None)
        .and_then(|builder| builder.build(&mut plugins));
    let config = match config {
        Ok(config) => config,
        Err(error) => return Outcome::Config { config: error.to_string() },
    };
    let linter = Linter::new(
        LintOptions::default(),
        ConfigStore::new(config, FxHashMap::default(), plugins),
        None,
    )
    .with_fix(FixKind::All);

    let path = case.cwd.join(&case.path);
    let options = LintServiceOptions::new(case.cwd.clone()).with_cross_module(case.cross_module);
    let file_system =
        CaseFileSystem { path: &path, code: &case.code, typescript: case.typescript, module };
    let service = LintService::new(linter, options);
    let mut messages = service.run_source(&file_system, vec![Arc::<OsStr>::from(path.as_os_str())]);

    // An error from the parser has no code, or the number of a TypeScript error instead of a rule
    let is_parse_error = |message: &&Message| {
        let code = &message.error.code;
        code.number.is_none() || code.scope.as_deref() == Some("TS")
    };
    if let Some(error) = messages.iter().find(is_parse_error) {
        return Outcome::Fatal { fatal: error.error.message.to_string() };
    }
    messages.sort_by_key(|message| message.span.start);
    let positions = Positions::new(&case.code);
    Outcome::Reports {
        reports: messages.iter().map(|message| describe(&case.code, &positions, message)).collect(),
    }
}

/// A recorded case with what the published ESLint original reported for it.
#[derive(Debug, Deserialize)]
struct RecordedCase {
    #[serde(flatten)]
    case: Case,
    expected: Vec<Report>,
}

/// Runs every case in a `cases/<plugin>/<rule>.jsonl` file and compares it with the original.
///
/// Each parity rule's own test calls it, and so does the faster test in `tasks/eslint_parity`
/// that `cargo mutants` runs.
///
/// @param `alias` - Second name to run the rule under, instead of the name in the file.
///
/// # Returns
/// One line per report, for a snapshot.
///
/// # Errors
/// Returns a text that shows the first differences.
///
/// # Panics
/// Panics if the file is missing or not valid.
pub fn check_recorded_cases(file: &Path, alias: Option<&str>) -> Result<String, String> {
    let content = std::fs::read_to_string(file)
        .unwrap_or_else(|error| panic!("no recorded cases at {}: {error}", file.display()));
    let mut differences = String::new();
    let mut reports = String::new();
    let (mut count, mut different) = (0, 0);
    for line in content.lines() {
        let RecordedCase { mut case, expected } = serde_json::from_str(line).unwrap();
        case.eslint_parity = true;
        if let Some(alias) = alias {
            case.rule = alias.to_string();
        }
        // Some originals skip test files, so this path must not look like one, as `fixtures/` does
        case.cwd = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src/eslint_parity/case_files")
            .join(&case.cwd);
        count += 1;
        let actual = lint(&case);
        // Oxc cannot parse it, so no rule runs. `compare.mjs` counts these apart too
        if matches!(actual, Outcome::Fatal { .. }) {
            continue;
        }
        if let Outcome::Reports { reports: actual } = &actual {
            for Report { message, line, column, end_line, end_column, .. } in actual {
                let _ = writeln!(reports, "{line}:{column}-{end_line}:{end_column} {message}");
            }
            if is_same(&expected, actual) {
                continue;
            }
        }
        different += 1;
        // The first few differences are enough to work on
        if different <= 10 {
            let options = serde_json::to_string(&case.options).unwrap();
            let _ = writeln!(
                differences,
                "{}\n  options {options}\n  want {expected:#?}\n  got  {actual:#?}\n",
                case.code
            );
        }
    }
    assert!(count > 0, "{} has no cases", file.display());
    if different == 0 {
        return Ok(reports);
    }
    Err(format!("{different} of {count} cases differ from the original:\n\n{differences}"))
}

/// Whether both lists hold the same reports. Some originals give a start without an end.
fn is_same(expected: &[Report], actual: &[Report]) -> bool {
    expected.len() == actual.len()
        && expected.iter().zip(actual).all(|(want, got)| {
            let mut got = got.clone();
            if want.end_line == 0 {
                (got.end_line, got.end_column) = (0, 0);
            }
            *want == got
        })
}
