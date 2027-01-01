//! Runs one recorded ESLint case through the linter.
//!
//! Every case goes through the real config loader, so options are parsed the same way as in a
//! user's `.oxlintrc.json`.

use std::{
    borrow::Cow,
    cell::OnceCell,
    collections::BTreeMap,
    ffi::OsStr,
    fmt::Write as _,
    io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use cow_utils::CowUtils;
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use oxc_allocator::Allocator;
use oxc_parser::Source;
use oxc_span::SourceType;
use oxc_type_aware::Request;

use super::{
    find_rule, needs_types,
    utils::{
        js_text::{from_units, half_of, units},
        node_path::HAS_CASE_SENSITIVE_FILES,
    },
};
use crate::{
    Config, ConfigStore, ConfigStoreBuilder, DisableDirectives, ExternalPluginStore, Fix, FixKind,
    LintOptions, LintService, LintServiceOptions, Linter, Message, Oxlintrc, PossibleFixes,
    RuntimeFileSystem, TsGoLintState,
    config::plugins::plugin_display_name,
    type_aware::{PANIC, TypeAwareLinter, TypeAwareOutput, UNPARSED, without_disabled},
};

/// Reads JSON as `JSON.parse` does, which takes half an emoji in an escape.
///
/// `serde_json` refuses it, so the text gets the character that `js_text.rs` has for such a half.
pub fn halves_from_json(json: &str) -> Cow<'_, str> {
    if !json.contains("\\ud") {
        return Cow::Borrowed(json);
    }
    let unit = |at: usize| {
        json.get(at..at + 6)?.strip_prefix("\\u").and_then(|hex| u16::from_str_radix(hex, 16).ok())
    };
    let mut text = String::with_capacity(json.len());
    let mut at = 0;
    while let Some(found) = json[at..].find('\\') {
        text.push_str(&json[at..at + found]);
        at += found;
        let size = match unit(at) {
            Some(0xD800..0xDC00) if matches!(unit(at + 6), Some(0xDC00..0xE000)) => 12,
            Some(half @ 0xD800..0xE000) => {
                text.push_str(&from_units([half]));
                at += 6;
                continue;
            }
            _ => 2,
        };
        text.push_str(&json[at..at + size]);
        at += size;
    }
    text.push_str(&json[at..]);
    Cow::Owned(text)
}

/// Writes half an emoji as an escape, as `JSON.stringify` does.
pub fn halves_to_json(json: &str) -> Cow<'_, str> {
    if !json.contains(|char| half_of(char).is_some()) {
        return Cow::Borrowed(json);
    }
    let mut text = String::with_capacity(json.len());
    for char in json.chars() {
        match half_of(char) {
            Some(half) => write!(text, "\\u{half:04x}").unwrap(),
            None => text.push(char),
        }
    }
    Cow::Owned(text)
}

/// One recorded case. `compare.mjs` adds `plugin` and `path` to what the recorder wrote.
#[derive(Debug, Clone, Deserialize)]
pub struct Case {
    pub plugin: String,
    pub rule: String,
    /// More rules to turn on, as `plugin/rule`, for a rule that only changes what another reports.
    #[serde(default)]
    pub also: Vec<String>,
    /// Leaves the reports of the `also` rules out of the outcome.
    #[serde(default)]
    pub only_own_reports: bool,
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
    /// The original read this file as a script because its config said so. Oxlint has no such
    /// setting, and `eslintParity` reads every file as a module first.
    #[serde(default)]
    pub script: bool,
    /// npm name of the original, if its tests read files. They are in `eslint_parity_files/`, and
    /// the case names that folder `/recorded-files`.
    #[serde(default)]
    pub files: Option<String>,
    /// The original only reports this on a file system that ignores the casing of names.
    #[serde(default)]
    pub ignores_casing: bool,
    /// Rules that read other files need the module graph.
    #[serde(default)]
    pub cross_module: bool,
    /// Compare with the original instead of keeping upstream Oxlint behavior.
    #[serde(default)]
    pub eslint_parity: bool,
    /// The rule reads types of this TypeScript project.
    #[serde(default)]
    pub typed: Option<TypedProject>,
}

/// What a case calls the folder of the files that it reads, and the same in capitals.
const FILES_ROOT: &str = "/recorded-files";
const FILES_ROOT_IN_CAPITALS: &str = "/RECORDED-FILES";

/// Where those files are on this machine.
fn files_folder(package: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("eslint_parity_files").join(package)
}

impl Case {
    /// A file that several rules lint at once, so it names none.
    fn of_file(cwd: &Path, path: &Path, code: &str) -> Self {
        Self {
            plugin: String::new(),
            rule: String::new(),
            code: code.to_string(),
            options: vec![],
            settings: Value::Null,
            globals: Value::Null,
            env: Value::Null,
            cwd: cwd.to_path_buf(),
            path: path.to_path_buf(),
            typescript: false,
            script: false,
            cross_module: false,
            eslint_parity: true,
            typed: None,
            files: None,
            ignores_casing: false,
            also: vec![],
            only_own_reports: false,
        }
    }

    /// Gives a case with files the real paths of this machine.
    ///
    /// `lint` calls it, and `Self::with_recorded_paths` turns the reports back.
    fn with_real_paths(&self) -> Self {
        let Some(package) = &self.files else { return self.clone() };
        let files = files_folder(package);
        // A test can run in a folder of its own inside the files
        let cwd = match self.cwd.strip_prefix(FILES_ROOT) {
            Ok(inside) => files.join(inside),
            Err(_) => files.clone(),
        };
        let folder = files.to_string_lossy();
        let in_capitals = folder.cow_to_uppercase();
        let expand_text = |text: &str| {
            text.cow_replace(FILES_ROOT, &folder)
                .cow_replace(FILES_ROOT_IN_CAPITALS, &in_capitals)
                .into_owned()
        };
        let expand =
            |value: &Value| serde_json::from_str(&expand_text(&value.to_string())).unwrap();
        Self {
            code: expand_text(&self.code),
            options: self.options.iter().map(expand).collect(),
            settings: expand(&self.settings),
            cwd,
            ..self.clone()
        }
    }

    /// Names the folder in the reports of a case as the case itself does.
    fn with_recorded_paths(&self, mut outcome: Outcome) -> Outcome {
        let Some(package) = &self.files else { return outcome };
        let Outcome::Reports { reports } = &mut outcome else { return outcome };
        let files = files_folder(package);
        let folder = files.to_string_lossy();
        let in_capitals = folder.cow_to_uppercase();
        let lines: Vec<&str> = self.code.split('\n').collect();
        // Each path in front of a column moves it by the same distance
        let distance = u32::try_from(folder.len() - FILES_ROOT.len()).unwrap();
        let shorten = |line: u32, column: u32| {
            let line = lines.get(line as usize - 1).copied().unwrap_or_default();
            let before =
                line.char_indices().nth(column as usize - 1).map_or(line.len(), |(at, _)| at);
            let paths = line[..before].matches(folder.as_ref()).count()
                + line[..before].matches(in_capitals.as_ref()).count();
            column - distance * u32::try_from(paths).unwrap()
        };
        for report in reports {
            report.column = shorten(report.line, report.column);
            report.end_column = shorten(report.end_line, report.end_column);
            let texts = std::iter::once(&mut report.message).chain(&mut report.fixed).chain(
                report.suggestions.iter_mut().flat_map(|it| [&mut it.message, &mut it.fixed]),
            );
            for text in texts {
                *text = text
                    .cow_replace(folder.as_ref(), FILES_ROOT)
                    .cow_replace(in_capitals.as_ref(), FILES_ROOT_IN_CAPITALS)
                    // A relative path to the root of the disk has a step for each folder on the way
                    .cow_replace(&"../".repeat(files.components().count() - 1), "../")
                    .into_owned();
            }
        }
        outcome
    }
}

/// The project that a typed case adds its code to.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
pub struct TypedProject {
    /// Folder of the project. The path of the case is relative to it.
    pub root: PathBuf,
    /// Name of the config file in that folder.
    pub tsconfig: String,
    /// Files that belong to the case alone, by their path below [`PROJECT_ROOT`]. `root` is a folder
    /// in there. Without any, `root` is a folder of the original.
    #[serde(default)]
    pub files: BTreeMap<String, ProjectFile>,
}

/// A file in the project of a single case.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(untagged)]
pub enum ProjectFile {
    Text(String),
    Link { link: String },
}

/// What a case calls the folder with a project of its own.
const PROJECT_ROOT: &str = "/recorded-project";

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
    /// Start and end of the edit of the fix, then of each suggestion, in UTF-16 units.
    ///
    /// `--fix` leaves out a fix that touches another one. So an edit that is shorter than the one of the
    /// original can run together with a fix that ESLint keeps apart from it, and both can break the code. The
    /// text after the fix does not show that. The committed cases leave this out, `compare.mjs` compares it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ranges: Vec<(i32, i32)>,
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
    pub script: bool,
}

impl RuntimeFileSystem for CaseFileSystem<'_> {
    fn read_source<'a>(
        &self,
        path: &Path,
        source_type: SourceType,
        allocator: &'a Allocator,
    ) -> io::Result<Source<'a>> {
        if path == self.path {
            let mut source_type = source_type.with_typescript(self.typescript);
            if self.script && source_type.is_unambiguous() {
                source_type = source_type.with_script(true);
            }
            return Ok(Source::from_str(self.code, source_type, allocator));
        }
        Source::read_from_file_with_source_type(path, source_type, allocator)
    }

    fn write_file(&self, _path: &Path, _content: &str) -> io::Result<()> {
        Err(io::Error::other("cases must not write files"))
    }
}

/// Serves the code of many typed cases from memory.
pub(super) struct MemoryFileSystem<'c>(pub(super) FxHashMap<PathBuf, &'c str>);

impl RuntimeFileSystem for MemoryFileSystem<'_> {
    fn read_source<'a>(
        &self,
        path: &Path,
        source_type: SourceType,
        allocator: &'a Allocator,
    ) -> io::Result<Source<'a>> {
        self.0
            .get(path)
            .map(|code| Source::from_str(code, source_type, allocator))
            .ok_or_else(|| io::Error::other("not a file of a case"))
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
        let line_text = &self.code[self.line_starts[line]..offset];
        // ESLint counts from behind the byte order mark, which only the file can start with
        let line_text = if line == 0 {
            line_text.strip_prefix('\u{feff}').unwrap_or(line_text)
        } else {
            line_text
        };
        let column = units(line_text).len();
        (u32::try_from(line).unwrap() + 1, u32::try_from(column).unwrap() + 1)
    }
}

fn apply(code: &str, fix: &Fix) -> String {
    let (start, end) = (fix.span.start as usize, fix.span.end as usize);
    format!("{}{}{}", &code[..start], fix.content, &code[end..])
}

/// Suggestions, then what `--fix` applies.
fn split_fixes(message: &Message) -> (Vec<&Fix>, Vec<&Fix>) {
    let fixes: &[Fix] = match &message.fixes {
        PossibleFixes::None => &[],
        PossibleFixes::Single(fix) => std::slice::from_ref(fix),
        PossibleFixes::Multiple(fixes) => fixes,
    };
    fixes.iter().partition(|fix| fix.kind.contains(FixKind::Suggestion))
}

fn describe(case: &Case, positions: &Positions<'_>, message: &Message) -> Report {
    let code = &case.code;
    // The full path would name the folder of this checkout, so only the name of the file stays
    let path = case.cwd.join(&case.path);
    let (line, column) = positions.at(message.span.start);
    let (end_line, end_column) = positions.at(message.span.end);
    let (suggestions, automatic) = split_fixes(message);
    // ESLint counts from behind the byte order mark. A fix that removes the mark starts at -1
    let mark = i32::from(code.starts_with('\u{feff}'));
    let offset = |byte: u32| i32::try_from(units(&code[..byte as usize]).len()).unwrap() - mark;
    let ranges = automatic.iter().take(1).chain(&suggestions);
    Report {
        ranges: ranges.map(|fix| (offset(fix.span.start), offset(fix.span.end))).collect(),
        message: message
            .error
            .message
            .cow_replace(&*path.to_string_lossy(), &case.path.to_string_lossy())
            .into_owned(),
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

/// Reads the options of a case the way `oxlint` reads a config file.
fn build_config(case: &Case) -> Result<(Config, ExternalPluginStore), Outcome> {
    let mut rule = vec![json!("error")];
    rule.extend(case.options.iter().cloned());
    let mut config = json!({
        "plugins": [case.plugin],
        "categories": {},
        "rules": { format!("{}/{}", case.plugin, case.rule): rule },
    });
    for name in &case.also {
        config["rules"][name] = json!("error");
        // The plugin of the rule is there already
        if name.strip_prefix(&case.plugin).is_some_and(|rest| rest.starts_with('/')) {
            continue;
        }
        // The name of a plugin can hold a slash too, as in `@next/next/no-img-element`
        if let (Some((plugin, _)), Some(plugins)) =
            (name.rsplit_once('/'), config["plugins"].as_array_mut())
        {
            plugins.push(json!(plugin));
        }
    }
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
    read_config(&config)
}

pub(super) fn read_config(
    config: &serde_json::Value,
) -> Result<(Config, ExternalPluginStore), Outcome> {
    let refused = |config: String| Outcome::Config { config };
    let oxlintrc = Oxlintrc::from_json_value(config).map_err(|error| refused(error.to_string()))?;
    let mut plugins = ExternalPluginStore::default();
    let config = ConfigStoreBuilder::from_oxlintrc(true, oxlintrc, None, &mut plugins, None)
        .and_then(|builder| builder.build(&mut plugins))
        .map_err(|error| refused(error.to_string()))?;
    Ok((config, plugins))
}

/// Runs the rules that need no types, and gives the disable comments that it saw.
fn lint_syntax(
    case: &Case,
    path: &Path,
    config: Config,
    plugins: ExternalPluginStore,
) -> Result<(Vec<Message>, Option<DisableDirectives>), Outcome> {
    let config = ConfigStore::new(config, FxHashMap::default(), plugins);
    let linter = Linter::new(LintOptions::default(), config, None).with_fix(FixKind::All);
    let options = LintServiceOptions::new(case.cwd.clone()).with_cross_module(case.cross_module);
    let file_system =
        CaseFileSystem { path, code: &case.code, typescript: case.typescript, script: case.script };
    let service = LintService::new(linter, options);
    let messages = service.run_source(&file_system, vec![Arc::<OsStr>::from(path.as_os_str())]);

    // An error from the parser has no code, or the number of a TypeScript error instead of a rule
    let is_parse_error = |message: &&Message| {
        let code = &message.error.code;
        // ESLint lints a file with a comment that it ignores
        let is_about_comment = code.scope.as_deref() == Some("eslint");
        (code.number.is_none() && !is_about_comment) || code.scope.as_deref() == Some("TS")
    };
    if let Some(error) = messages.iter().find(is_parse_error) {
        return Err(Outcome::Fatal { fatal: error.error.message.to_string() });
    }
    Ok((messages, service.directives_store().take(path)))
}

fn describe_all(case: &Case, mut messages: Vec<Message>) -> Outcome {
    messages.sort_by_key(|message| message.span.start);
    // A comment in the code can turn on more rules
    messages.retain(|message| {
        let code = &message.error.code;
        let is_from = |plugin: &str, rule: &str| {
            code.scope.as_deref() == Some(plugin_display_name(plugin))
                && code.number.as_deref() == Some(rule)
        };
        if !case.eslint_parity {
            // Upstream reads no such comment, and gives some rules the name of another plugin
            return !case.only_own_reports || code.number.as_deref() == Some(&*case.rule);
        }
        is_from(&case.plugin, &case.rule)
            || !case.only_own_reports
                && case
                    .also
                    .iter()
                    .map(|name| name.rsplit_once('/').unwrap_or(("eslint", name)))
                    .any(|it| is_from(it.0, it.1))
    });
    let positions = Positions::new(&case.code);
    Outcome::Reports {
        reports: messages.iter().map(|message| describe(case, &positions, message)).collect(),
    }
}

/// Lints one case the way the `oxlint` binary would.
///
/// `tasks/eslint_parity` calls it for the comparison tables, and every parity rule's test calls
/// it for that rule's recorded cases.
///
/// # Panics
/// Panics if the temp folder does not take the files that the case brings.
pub fn lint(case: &Case) -> Outcome {
    let mut case = case.with_real_paths();
    // A rule that reads files finds the ones of the case in a folder on disk
    let mut folders = ProjectFolders::default();
    if let Some(project) = case.typed.as_ref().filter(|project| !project.files.is_empty()) {
        case.cwd = folders.add(project).expect("the temp folder takes new files");
    }
    if let Some(project) = &case.typed
        && let Some(options) = case.settings.pointer_mut("/languageOptions/parserOptions")
        && options.get("project").is_some()
    {
        options["tsconfigRootDir"] = json!(project.root);
    }
    let case = &case;
    let path = case.cwd.join(&case.path);
    let outcome = build_config(case)
        .and_then(|(config, plugins)| lint_syntax(case, &path, config, plugins))
        .map_or_else(|outcome| outcome, |(messages, _)| describe_all(case, messages));
    case.with_recorded_paths(outcome)
}

/// A change to a file. Offsets count bytes.
#[derive(Debug, Serialize)]
pub struct Edit {
    message: Option<String>,
    start: u32,
    end: u32,
    text: String,
}

/// A report of one of many rules.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileReport {
    rule: String,
    message: String,
    line: u32,
    column: u32,
    end_line: u32,
    end_column: u32,
    fix: Option<Edit>,
    suggestions: Vec<Edit>,
}

/// Lints a real file with every rule of a config, given as the content of an `.oxlintrc.json`.
///
/// `compare-targets.mjs` uses it through the `eslint_parity_files` binary. A fix stays an edit here,
/// because the fixed text of a large file for each of its reports would be too much to print.
///
/// # Errors
/// Returns the outcome if the config is refused or Oxc cannot parse the file.
pub fn lint_file(
    config: &Value,
    cwd: &Path,
    path: &Path,
    code: &str,
) -> Result<Vec<FileReport>, Outcome> {
    let (config, plugins) = read_config(config)?;
    let case = Case::of_file(cwd, path, code);
    let (messages, _) = lint_syntax(&case, path, config, plugins)?;
    Ok(describe_file(code, messages))
}

/// Lints real files with a config whose rules read types, in one run of the checker.
///
/// `compare-targets.mjs` uses it through `eslint_parity_files --types`. The checker finds the
/// `tsconfig.json` of each file, and reads all other files from the disk.
///
/// @param `files` - Absolute path and text of each file.
/// @returns One result per file, in the same order.
///
/// # Errors
/// Returns a text if the config is refused, or if TypeScript cannot load a file.
pub fn lint_files_with_types(
    config: &Value,
    cwd: &Path,
    files: &[(PathBuf, String)],
) -> Result<Vec<Result<Vec<FileReport>, Outcome>>, String> {
    let (config, plugins) =
        read_config(config).map_err(|outcome| format!("bad config: {outcome:?}"))?;
    let store = ConfigStore::new(config.clone(), FxHashMap::default(), plugins);
    let options = LintOptions { fix: FixKind::All, ..LintOptions::default() };
    let typed = match TypeAwareLinter::new(options, &store, cwd) {
        Some(linter) => {
            let paths = files.iter().map(|(path, _)| path.to_string_lossy().to_string());
            let texts =
                files.iter().map(|(path, code)| (path.to_string_lossy().to_string(), code.clone()));
            linter.lint(Request {
                files: paths.collect(),
                source_overrides: texts.collect(),
                cwd: cwd.to_string_lossy().into_owned(),
                ..Request::default()
            })?
        }
        None => TypeAwareOutput::default(),
    };
    Ok(files
        .par_iter()
        .map(|(path, code)| {
            let case = Case::of_file(cwd, path, code);
            let plugins = ExternalPluginStore::default();
            let (mut messages, directives) = lint_syntax(&case, path, config.clone(), plugins)?;
            let found = typed.messages.get(path).cloned().unwrap_or_default();
            let marked = |mark: &str| {
                found.iter().find_map(|it| it.error.message.strip_prefix(mark)).map(str::to_string)
            };
            if let Some(panic) = marked(PANIC) {
                return Err(Outcome::Panic { panic });
            }
            if let Some(fatal) = marked(UNPARSED) {
                return Err(Outcome::Fatal { fatal });
            }
            messages.extend(without_disabled(found, directives.as_ref()));
            Ok(describe_file(code, messages))
        })
        .collect())
}

fn describe_file(code: &str, mut messages: Vec<Message>) -> Vec<FileReport> {
    messages.sort_by_key(|message| message.span.start);
    let positions = Positions::new(code);
    messages
        .iter()
        .map(|message| {
            let (line, column) = positions.at(message.span.start);
            let (end_line, end_column) = positions.at(message.span.end);
            let (suggestions, automatic) = split_fixes(message);
            let edit = |fix: &Fix| Edit {
                message: fix.message.as_deref().map(ToString::to_string),
                start: fix.span.start,
                end: fix.span.end,
                text: fix.content.to_string(),
            };
            FileReport {
                rule: message.error.code.number.as_deref().unwrap_or_default().to_string(),
                message: message.error.message.to_string(),
                line,
                column,
                end_line,
                end_column,
                fix: automatic.first().map(|fix| edit(fix)),
                suggestions: suggestions.into_iter().map(edit).collect(),
            }
        })
        .collect()
}

/// Every parity rule with the options of its recorded cases. The fuzz target runs them all at once.
pub struct RuleSet {
    /// Name with its plugin, and every list of options that a case has.
    rules: Vec<(String, Vec<Vec<Value>>)>,
    plugins: Vec<String>,
    /// Built when a program first asks for that choice of options.
    configs: Vec<OnceCell<Config>>,
}

impl RuleSet {
    /// # Panics
    /// Panics if the recorded cases cannot be read.
    pub fn every_parity_rule() -> Self {
        let cases = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/eslint_parity/cases");
        let mut rules = vec![];
        let mut plugins = vec![];
        for plugin in std::fs::read_dir(cases).unwrap() {
            let plugin = plugin.unwrap().path();
            // The cases of a port of a library name no rule
            if plugin.ends_with("utils") {
                continue;
            }
            for file in std::fs::read_dir(plugin).unwrap() {
                let content = std::fs::read_to_string(file.unwrap().path()).unwrap();
                let mut options: Vec<Vec<Value>> = vec![];
                let mut name = String::new();
                for line in content.lines() {
                    let RecordedCase { case, expected } =
                        serde_json::from_str(&halves_from_json(line)).unwrap();
                    // Without an answer, the original refuses the options, and so does the rule
                    if case.typed.is_some() || expected.is_none() {
                        continue;
                    }
                    name = format!("{}/{}", case.plugin, case.rule);
                    if !plugins.contains(&case.plugin) {
                        plugins.push(case.plugin);
                    }
                    if !options.contains(&case.options) {
                        options.push(case.options);
                    }
                }
                if !name.is_empty() {
                    rules.push((name, options));
                }
            }
        }
        Self { rules, plugins, configs: std::iter::repeat_with(OnceCell::new).take(256).collect() }
    }

    /// Lints one program. A panic of a rule goes through to the caller.
    ///
    /// @param `choice` - Picks the options of each rule.
    ///
    /// # Panics
    /// Panics if a rule refuses the options of its own cases.
    pub fn lint(&self, path: &str, code: &str, choice: u8) {
        let choice = usize::from(choice);
        let config = self.configs[choice].get_or_init(|| {
            let rules: serde_json::Map<_, _> = self
                .rules
                .iter()
                .map(|(name, options)| {
                    let mut entry = vec![json!("error")];
                    entry.extend(options[choice % options.len()].iter().cloned());
                    (name.clone(), entry.into())
                })
                .collect();
            read_config(&json!({
                "plugins": self.plugins,
                "categories": {},
                "options": { "eslintParity": true },
                "rules": rules,
            }))
            .expect("recorded options are valid")
            .0
        });
        // Some options make a rule list every file of this folder or of `..`, so neither may exist
        let cwd = Path::new("/eslint-parity/fuzz/project");
        let path = cwd.join(path);
        let case = Case::of_file(cwd, &path, code);
        // A program that Oxc cannot parse says nothing about the rules
        let _ = lint_syntax(&case, &path, config.clone(), ExternalPluginStore::default());
    }
}

/// Which part of Oxlint runs the rule of a case.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunsIn {
    /// The regular pass. Some originals are tested with types but never read them.
    RegularPass,
    /// The type checker inside this process.
    TypedPass,
    /// The separate type-aware process.
    TypeAwareProcess,
}

/// `lint` takes the cases of the regular pass, `lint_typed` a batch of one of the other two.
pub fn runs_in(case: &Case) -> RunsIn {
    if case.typed.is_none() {
        return RunsIn::RegularPass;
    }
    match find_rule(&case.plugin, &case.rule, case.eslint_parity) {
        Some(rule)
            if rule
                .from_configuration(Value::Array(case.options.clone()))
                .map_or(true, |rule| needs_types(&rule)) =>
        {
            RunsIn::TypedPass
        }
        Some(rule) if rule.is_tsgolint_rule() => RunsIn::TypeAwareProcess,
        _ => RunsIn::RegularPass,
    }
}

/// Text files of a project by their path in it, without projects in its subfolders.
fn read_project(folder: &Path, files: &mut Vec<(PathBuf, String)>) {
    read_folder(folder, Path::new(""), files, &|path| {
        !path.join("tsconfig.json").exists() && !path.ends_with("node_modules")
    });
}

/// @param `inside` - Path of the folder in the names of the files.
/// @param `enters` - Whether a folder in it counts.
fn read_folder(
    folder: &Path,
    inside: &Path,
    files: &mut Vec<(PathBuf, String)>,
    enters: &dyn Fn(&Path) -> bool,
) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let (path, name) = (entry.path(), inside.join(entry.file_name()));
        if !path.is_dir() {
            files.extend(std::fs::read_to_string(&path).ok().map(|text| (name, text)));
        } else if enters(&path) {
            read_folder(&path, &name, files, enters);
        }
    }
}

/// The projects of cases that bring their own files, on disk since they can hold links.
#[derive(Default)]
struct ProjectFolders(Vec<PathBuf>);

impl ProjectFolders {
    /// Writes the files of a case.
    ///
    /// @returns The folder that stands for `project.root`.
    fn add(&mut self, project: &TypedProject) -> std::io::Result<PathBuf> {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let name = format!("eslint-parity-{}-{count}", std::process::id());
        let folder = std::env::temp_dir().canonicalize()?.join(name);
        self.0.push(folder.clone());
        let moved =
            |text: &str| text.cow_replace(PROJECT_ROOT, &folder.to_string_lossy()).into_owned();
        for (path, file) in &project.files {
            let path = folder.join(path);
            std::fs::create_dir_all(path.parent().unwrap())?;
            match file {
                ProjectFile::Text(text) => std::fs::write(path, moved(text))?,
                #[cfg(unix)]
                ProjectFile::Link { link } => std::os::unix::fs::symlink(moved(link), path)?,
                #[cfg(windows)]
                ProjectFile::Link { link } => std::os::windows::fs::symlink_dir(moved(link), path)?,
                #[cfg(not(any(unix, windows)))]
                ProjectFile::Link { .. } => {}
            }
        }
        Ok(moved(&project.root.to_string_lossy()).into())
    }

    /// Gives the folder its recorded name again in the messages about one of its files.
    fn with_recorded_names(&self, path: &Path, mut outcome: Outcome) -> Outcome {
        if let Outcome::Reports { reports } = &mut outcome
            && let Some(folder) = self.0.iter().find(|folder| path.starts_with(folder))
        {
            for Report { message, .. } in reports {
                *message =
                    message.cow_replace(&*folder.to_string_lossy(), PROJECT_ROOT).into_owned();
            }
        }
        outcome
    }
}

impl Drop for ProjectFolders {
    fn drop(&mut self) {
        for folder in &self.0 {
            let _ = std::fs::remove_dir_all(folder);
        }
    }
}

/// Lints typed cases through the type-aware linter that `oxlint` starts.
///
/// One process start per case would take hours, so every case gets a copy of its project in
/// memory and one process lints them all. A copy sits next to the original folder, where
/// `../tsconfig.json` and `node_modules` are found the same way.
///
/// `tasks/eslint_parity` calls it in batches.
///
/// @param `with_own_library` - Whether to read the library files of `tsrs`, as users get them.
///
/// # Panics
/// Panics if the npm packages in `tasks/eslint_parity` are missing.
pub fn lint_typed(cases: &[Case], with_own_library: bool) -> Vec<Outcome> {
    if with_own_library {
        return lint_typed_with(cases, &[], None);
    }
    // The original read the library files of its own TypeScript version
    let default_lib = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tasks/eslint_parity/node_modules/typescript/lib")
        .canonicalize()
        .expect("`pnpm install --ignore-scripts` ran in tasks/eslint_parity");
    let files = ["array", "collection", "error", "typedarrays"].map(|name| {
        // Version 7 looks for these under a new name
        let text = std::fs::read_to_string(default_lib.join(format!("lib.esnext.{name}.d.ts")));
        let path = default_lib.join(format!("lib.es2026.{name}.d.ts"));
        (path.to_string_lossy().to_string(), text.unwrap_or_default())
    });
    let default_lib = default_lib.to_string_lossy();
    lint_typed_with(cases, &files, Some(&default_lib))
}

/// [`lint_typed`] with files from the repository alone, for `cargo test`.
///
/// `case_projects/types` stands in for the npm packages that the projects read, and the library
/// files come from `tsrs`.
fn lint_committed_typed(cases: &[Case]) -> Vec<Outcome> {
    let projects = committed_projects();
    let mut files = vec![];
    read_folder(&projects.join("types"), Path::new(""), &mut files, &|_| true);
    let packages = projects.join("node_modules");
    let files: Vec<(String, String)> = files
        .into_iter()
        .map(|(name, text)| (packages.join(name).to_string_lossy().to_string(), text))
        .collect();
    lint_typed_with(cases, &files, None)
}

fn committed_projects() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src/eslint_parity/case_projects")
}

/// @param `extra` - More files in memory, by absolute path.
/// @param `default_lib` - Folder of the `lib.*.d.ts` files, in place of the ones of `tsrs`.
fn lint_typed_with(
    cases: &[Case],
    extra: &[(String, String)],
    default_lib: Option<&str>,
) -> Vec<Outcome> {
    let mut projects: FxHashMap<&TypedProject, Vec<(PathBuf, String)>> = FxHashMap::default();
    let mut outcomes: Vec<Option<Outcome>> = vec![None; cases.len()];
    let mut configs = FxHashMap::default();
    let mut directives = FxHashMap::default();
    let mut memory: FxHashMap<String, String> = extra.iter().cloned().collect();
    let mut paths: Vec<(usize, PathBuf)> = vec![];
    let mut sources = FxHashMap::default();
    let mut project_folders = ProjectFolders::default();

    for (index, case) in cases.iter().enumerate() {
        let project = case.typed.as_ref().expect("the caller only passes typed cases");
        let files = projects.entry(project).or_insert_with(|| {
            let mut files = vec![];
            if project.files.is_empty() {
                read_project(&project.root, &mut files);
            }
            // Type-aware linters only look for this name
            if project.tsconfig != "tsconfig.json"
                && let Some(at) = files.iter().position(|(name, _)| name == &project.tsconfig)
            {
                let text = files[at]
                    .1
                    .cow_replace("./tsconfig.json", "./tsconfig.original.json")
                    .into_owned();
                for (name, _) in &mut files {
                    if name == Path::new("tsconfig.json") {
                        *name = "tsconfig.original.json".into();
                    }
                }
                files.push(("tsconfig.json".into(), text));
            }
            files
        });
        let folder = if project.files.is_empty() {
            let mut folder = project.root.clone().into_os_string();
            folder.push(format!("-case-{index}"));
            PathBuf::from(folder)
        } else {
            project_folders.add(project).expect("the temp folder takes new files")
        };
        let path = folder.join(&case.path);
        // The property test changes the code. Other files can read it from the disk through a link.
        if !project.files.is_empty() && path.exists() {
            std::fs::write(&path, &case.code).expect("the temp folder takes changes");
        }
        let checked = build_config(case).and_then(|(config, plugins)| {
            // The pass with types reads a `.js` file as JavaScript, whatever parser the original had.
            // What only TypeScript accepts, such as `let a; let a;`, is a syntax error there
            let case = &Case { typescript: false, ..case.clone() };
            let (_, found) = lint_syntax(case, &path, config.clone(), plugins)?;
            Ok((config, found))
        });
        match checked {
            Err(outcome) => outcomes[index] = Some(outcome),
            Ok((config, found)) => {
                configs.insert(folder.clone(), config);
                directives.extend(found.map(|found| (path.clone(), found)));
                for (name, text) in files {
                    memory.insert(folder.join(name).to_string_lossy().to_string(), text.clone());
                }
                sources.insert(path.clone(), case.code.as_str());
                paths.push((index, path));
            }
        }
    }

    let cwd = cases.first().map_or_default(|case| case.cwd.clone());
    // Each case has its own config for its rule, but this option only counts in the root config
    let is_parity = cases.first().is_some_and(|case| case.eslint_parity);
    let base = json!({ "categories": {}, "options": { "eslintParity": is_parity } });
    let Ok((base, plugins)) = read_config(&base) else { unreachable!("the config is valid") };
    let mut messages: FxHashMap<PathBuf, Result<Vec<Message>, String>> = FxHashMap::default();
    let config = ConfigStore::new(base, configs, plugins);
    let options = LintOptions { fix: FixKind::All, ..LintOptions::default() };
    let run = if let Some(linter) = TypeAwareLinter::new(options, &config, &cwd) {
        // Rules declared with `types` run inside this process
        memory.extend(
            sources
                .iter()
                .map(|(path, code)| (path.to_string_lossy().to_string(), code.to_string())),
        );
        let files = paths.iter().map(|(_, path)| path.to_string_lossy().to_string()).collect();
        let request = Request {
            files,
            source_overrides: memory,
            cwd: cwd.to_string_lossy().into_owned(),
            default_lib: default_lib.map(str::to_string),
            ..Request::default()
        };
        linter.lint(request).map(|output| {
            let found = output.messages.into_iter().flat_map(|(path, messages)| {
                without_disabled(messages, directives.get(&path))
                    .into_iter()
                    .map(|message| (Some(path.clone()), message))
                    .collect::<Vec<_>>()
            });
            // An error in the `tsconfig.json` has no place in the originals' reports
            found.collect()
        })
    } else {
        let os_paths: Vec<Arc<OsStr>> =
            paths.iter().map(|(_, path)| path.as_os_str().into()).collect();
        TsGoLintState::try_new(&cwd, config, FixKind::All).and_then(|state| {
            let directives = Arc::new(Mutex::new(directives));
            state.lint_sources(&os_paths, &MemoryFileSystem(sources), &directives, memory)
        })
    };
    match run {
        Ok(found) => {
            for (path, message) in found {
                let Some(path) = path else { continue };
                // A config error is reported on the `tsconfig.json`
                if path.extension().is_some_and(|extension| extension == "json") {
                    for (_, case_path) in &paths {
                        if case_path.starts_with(path.parent().unwrap()) {
                            let help = message.error.help.clone().unwrap_or_default().to_string();
                            messages.insert(case_path.clone(), Err(help));
                        }
                    }
                } else if let Ok(messages) = messages.entry(path).or_insert_with(|| Ok(vec![])) {
                    messages.push(message);
                }
            }
            for (index, path) in paths {
                outcomes[index] = Some(match messages.remove(&path) {
                    Some(Err(config)) => Outcome::Config { config },
                    Some(Ok(messages)) => {
                        let marked = |mark: &str| {
                            messages.iter().find_map(|it| it.error.message.strip_prefix(mark))
                        };
                        if let Some(panic) = marked(PANIC) {
                            Outcome::Panic { panic: panic.to_string() }
                        } else if let Some(fatal) = marked(UNPARSED) {
                            Outcome::Fatal { fatal: fatal.to_string() }
                        } else {
                            let outcome = describe_all(&cases[index], messages);
                            project_folders.with_recorded_names(&path, outcome)
                        }
                    }
                    None => Outcome::Reports { reports: vec![] },
                });
            }
        }
        // The process stops at the first bad rule or crash, so look for the case that caused it
        Err(_) if paths.len() > 1 => {
            let indexes: Vec<usize> = paths.into_iter().map(|(index, _)| index).collect();
            for half in indexes.chunks(indexes.len().div_ceil(2)) {
                let part: Vec<Case> = half.iter().map(|index| cases[*index].clone()).collect();
                let outcomes_of_half = lint_typed_with(&part, extra, default_lib);
                for (index, outcome) in half.iter().zip(outcomes_of_half) {
                    outcomes[*index] = Some(outcome);
                }
            }
        }
        Err(error) => {
            for (index, _) in paths {
                outcomes[index] = Some(Outcome::Panic { panic: error.clone() });
            }
        }
    }
    outcomes.into_iter().map(|outcome| outcome.expect("every case has an outcome")).collect()
}

/// A recorded case with what the published ESLint original reported for it.
#[derive(Debug, Deserialize)]
struct RecordedCase {
    #[serde(flatten)]
    case: Case,
    /// `null` if the original refuses the options, so Oxlint has to refuse them too.
    expected: Option<Vec<Report>>,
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
    // Oxlint gives its threads this stack too, and some cases need more than the usual one
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(super::LINT_THREAD_STACK_SIZE)
            .spawn_scoped(scope, || check_cases_on_this_thread(file, alias))
            .unwrap()
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

fn check_cases_on_this_thread(file: &Path, alias: Option<&str>) -> Result<String, String> {
    // A file of `cases/utils/` holds cases of a port, which the tests run like the ones of rules
    if file.parent().is_some_and(|folder| folder.ends_with("cases/utils")) {
        return super::port_cases::check_port_cases(file).map(|()| String::new());
    }
    let content = std::fs::read_to_string(file)
        .unwrap_or_else(|error| panic!("no recorded cases at {}: {error}", file.display()));
    let mut differences = String::new();
    let mut reports = String::new();
    let mut different = 0;
    let mut cases = vec![];
    let mut all_expected = vec![];
    for line in content.lines() {
        let RecordedCase { mut case, expected } =
            serde_json::from_str(&halves_from_json(line)).unwrap();
        case.eslint_parity = true;
        if let Some(alias) = alias {
            case.rule = alias.to_string();
        }
        // Some originals skip test files, so this path must not look like one, as `fixtures/` does
        case.cwd = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src/eslint_parity/case_files")
            .join(&case.cwd);
        if let Some(project) = &mut case.typed {
            project.root = committed_projects().join(&project.root);
        }
        // Linux gives another truth, and the tests of the original leave such a case out as well
        if case.ignores_casing && *HAS_CASE_SENSITIVE_FILES {
            continue;
        }
        cases.push(case);
        all_expected.push(expected);
    }
    // All cases of a file run the same rule, but not all of them have a project
    let (typed, regular): (Vec<usize>, Vec<usize>) =
        (0..cases.len()).partition(|index| runs_in(&cases[*index]) != RunsIn::RegularPass);
    let mut outcomes: Vec<(usize, Outcome)> =
        regular.into_iter().map(|index| (index, lint(&cases[index]))).collect();
    for batch in typed.chunks(256) {
        let part: Vec<Case> = batch.iter().map(|index| cases[*index].clone()).collect();
        outcomes.extend(batch.iter().copied().zip(lint_committed_typed(&part)));
    }
    outcomes.sort_unstable_by_key(|(index, _)| *index);

    let count = cases.len();
    for (index, actual) in outcomes {
        let (case, expected) = (&cases[index], &all_expected[index]);
        // Oxc cannot parse it, so no rule runs. `compare.mjs` counts these apart too
        if matches!(actual, Outcome::Fatal { .. }) {
            continue;
        }
        if expected.is_none() && matches!(actual, Outcome::Config { .. }) {
            continue;
        }
        if let (Outcome::Reports { reports: actual }, Some(expected)) = (&actual, expected) {
            // Linux leaves these cases out, and the snapshot has to be the same everywhere
            if !case.ignores_casing {
                for Report { message, line, column, end_line, end_column, .. } in actual {
                    let _ = writeln!(reports, "{line}:{column}-{end_line}:{end_column} {message}");
                }
            }
            if is_same(expected, actual) {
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
        return Ok(halves_to_json(&reports).into_owned());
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
            if want.ranges.is_empty() {
                got.ranges.clear();
            }
            *want == got
        })
}
