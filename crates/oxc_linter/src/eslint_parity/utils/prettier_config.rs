//! The options that Prettier finds for a file, and whether `.prettierignore` leaves it out.
//!
//! Port of `resolveConfig` and `getFileInfo` of the npm package `prettier`. Prettier also runs configs
//! written in JavaScript. Oxlint cannot, so those give an error that the rule reports.

use std::{
    fs,
    hash::Hash,
    path::{Path, PathBuf},
    sync::{Arc, RwLock},
};

use cow_utils::CowUtils;
use rustc_hash::FxHashMap;
use saphyr::{LoadableYamlNode, Scalar, Yaml};
use serde_json::{Map, Number, Value};

use oxc_allocator::Allocator;
use oxc_ast::ast::{Expression, ObjectPropertyKind, PropertyKey, Statement, UnaryOperator};
use oxc_parser::Source;
use oxc_resolver::{ResolveOptions, Resolver};
use oxc_span::SourceType;

use super::{
    js_text::js_text,
    minimatch::{GlobOptions, Minimatch},
    node_ignore::NodeIgnore,
    node_path,
};

/// Options by name, as a config file has them.
pub type Options = Map<String, Value>;

/// Names of config files, in the order in which Prettier looks for them in a folder.
const CONFIG_FILES: [&str; 20] = [
    "package.json",
    "package.yaml",
    ".prettierrc",
    ".prettierrc.json",
    ".prettierrc.yml",
    ".prettierrc.yaml",
    ".prettierrc.json5",
    ".prettierrc.js",
    "prettier.config.js",
    ".prettierrc.ts",
    "prettier.config.ts",
    ".prettierrc.mjs",
    "prettier.config.mjs",
    ".prettierrc.mts",
    "prettier.config.mts",
    ".prettierrc.cjs",
    "prettier.config.cjs",
    ".prettierrc.cts",
    "prettier.config.cts",
    ".prettierrc.toml",
];

/// What was found once, by folder or file. Most files of a run share their config.
#[derive(Debug)]
struct Cache<K, V>(RwLock<FxHashMap<K, V>>);

impl<K, V> Default for Cache<K, V> {
    fn default() -> Self {
        Self(RwLock::default())
    }
}

impl<K: Eq + Hash + Clone, V: Clone> Cache<K, V> {
    /// Two threads can load the same entry at once. Both get the same value then.
    fn get_or_load(&self, key: &K, load: impl FnOnce() -> V) -> V {
        if let Some(value) = self.0.read().unwrap().get(key) {
            return value.clone();
        }
        let value = load();
        self.0.write().unwrap().insert(key.clone(), value.clone());
        value
    }
}

/// Why a file could not be read, as a part of the message of the rule.
type Reason = Arc<str>;

/// Everything that Prettier reads from disk to find the options of a file.
///
/// The rule keeps one for its lifetime, as the original keeps its caches until ESLint ends.
#[derive(Debug, Default)]
pub struct PrettierConfigs {
    /// The closest config at or above a folder.
    configs: Cache<PathBuf, FoundConfig>,
    /// The `.editorconfig` files that count for a folder, the closest first.
    editor_configs: Cache<PathBuf, Arc<[Arc<EditorConfig>]>>,
    /// By path, and whether files in `node_modules` count.
    ignore_files: Cache<(Option<PathBuf>, bool), FoundIgnoreFile>,
}

type FoundConfig = Result<Option<Arc<ConfigFile>>, Reason>;
type FoundIgnoreFile = Result<Arc<NodeIgnore>, Reason>;

impl PrettierConfigs {
    /// `prettier.resolveConfig(file, { editorconfig: true })`
    ///
    /// # Errors
    /// Returns the reason if the config is JavaScript or broken.
    pub fn resolve(&self, file: &Path) -> Result<Options, Reason> {
        let folder = file.parent().unwrap_or(file);
        let mut options = self.editor_options(folder, file);
        if let Some(config) = self.closest_config(folder)? {
            options.extend(config.options_for(file));
        }
        Ok(options)
    }

    fn closest_config(&self, folder: &Path) -> FoundConfig {
        self.configs.get_or_load(&folder.to_path_buf(), || {
            for name in CONFIG_FILES {
                let file = folder.join(name);
                if file.is_file()
                    && let Some(config) = ConfigFile::load(&file, name)?
                {
                    return Ok(Some(Arc::new(config)));
                }
            }
            folder.parent().map_or(Ok(None), |parent| self.closest_config(parent))
        })
    }

    fn editor_options(&self, folder: &Path, file: &Path) -> Options {
        let path = to_slashes(file);
        let mut found = Options::new();
        for config in self.editor_configs(folder).iter().rev() {
            for (glob, properties) in &config.sections {
                if glob.matches(&path) {
                    found.extend(properties.clone());
                }
            }
        }
        editor_config_to_prettier(found)
    }

    fn editor_configs(&self, folder: &Path) -> Arc<[Arc<EditorConfig>]> {
        self.editor_configs.get_or_load(&folder.to_path_buf(), || {
            let mut configs = vec![];
            if let Ok(content) = fs::read(folder.join(".editorconfig")) {
                configs.push(Arc::new(EditorConfig::parse(
                    &String::from_utf8_lossy(&content),
                    &to_slashes(folder),
                )));
            }
            let is_project_root = folder.join(".git").symlink_metadata().is_ok()
                || folder.join(".hg").symlink_metadata().is_ok_and(|found| found.is_dir());
            if !is_project_root
                && !configs.first().is_some_and(|config| config.is_root)
                && let Some(parent) = folder.parent()
            {
                configs.extend(self.editor_configs(parent).iter().cloned());
            }
            configs.into()
        })
    }

    /// The `ignored` of `prettier.getFileInfo(file, options)`.
    ///
    /// # Errors
    /// Returns the reason if a pattern is not valid.
    pub fn is_ignored(&self, file: &Path, cwd: &Path, options: &Options) -> Result<bool, Reason> {
        let with_node_modules = options.get("withNodeModules").is_some_and(is_truthy);
        let ignore_files: Vec<Option<PathBuf>> = match options.get("ignorePath") {
            None => vec![Some(cwd.join(".prettierignore"))],
            Some(Value::Array(paths)) if paths.is_empty() => vec![None],
            Some(Value::Array(paths)) => {
                paths.iter().map(|path| path.as_str().map(|path| cwd.join(path))).collect()
            }
            Some(path) => {
                vec![path.as_str().filter(|path| !path.is_empty()).map(|path| cwd.join(path))]
            }
        };
        for ignore_file in ignore_files {
            let folder = ignore_file.as_deref().and_then(Path::parent).unwrap_or(cwd);
            let path = node_path::relative(&to_slashes(folder), &to_slashes(file));
            let patterns =
                self.ignore_files.get_or_load(&(ignore_file.clone(), with_node_modules), || {
                    let content = ignore_file.map(|file| fs::read(file).unwrap_or_default());
                    let content = String::from_utf8_lossy(content.as_deref().unwrap_or_default());
                    let mut lines: Vec<String> = content
                        .split('\n')
                        .map(|line| line.strip_suffix('\r').unwrap_or(line).to_string())
                        .collect();
                    if !with_node_modules {
                        lines.push("node_modules".to_string());
                    }
                    NodeIgnore::new(&lines).map(Arc::new).map_err(Into::into)
                })?;
            if patterns.ignores(&path) {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(value) => value.as_f64() != Some(0.0),
        Value::String(value) => !value.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

/// A path as the globs of both config formats read it.
fn to_slashes(path: &Path) -> String {
    let path = path.to_string_lossy();
    if cfg!(windows) { path.cow_replace('\\', "/").into_owned() } else { path.into_owned() }
}

/// A `.prettierrc`, or one of its other names.
#[derive(Debug)]
struct ConfigFile {
    folder: String,
    options: Options,
    overrides: Vec<Override>,
}

#[derive(Debug)]
struct Override {
    files: Vec<OverrideGlob>,
    exclude_files: Vec<OverrideGlob>,
    options: Options,
}

impl ConfigFile {
    /// Reads a config file.
    ///
    /// # Returns
    /// `None` for a `package.json` without Prettier options, which Prettier passes over.
    fn load(file: &Path, name: &str) -> Result<Option<Self>, Reason> {
        let shown = to_slashes(file);
        let value = if name.starts_with("package.") {
            // Prettier skips a broken one too
            let value = read_value(file).unwrap_or_default();
            match value.get("prettier") {
                Some(value) if is_truthy(value) => value.clone(),
                _ => return Ok(None),
            }
        } else {
            read_value(file).map_err(|reason| format!("`{shown}` {reason}"))?
        };
        let value = match value {
            // The name of a package that holds the config
            Value::String(package) if !package.is_empty() => load_shared_config(file, &package)
                .map_err(|reason| {
                    format!("the config `{package}` that `{shown}` names {reason}")
                })?,
            value => value,
        };
        let mut options = match value {
            Value::Object(options) => options,
            Value::Number(_) | Value::Bool(true) => {
                return Err(format!("`{shown}` has to hold an object").into());
            }
            // An empty file
            _ => Options::new(),
        };
        options.remove("$schema");
        let overrides = match options.remove("overrides") {
            Some(Value::Array(overrides)) => overrides.into_iter().map(Override::new).collect(),
            _ => vec![],
        };
        let folder = to_slashes(file.parent().unwrap_or(file));
        Ok(Some(Self { folder, options, overrides }))
    }

    /// `mergeOverrides(configResult, filePath)`
    fn options_for(&self, file: &Path) -> Options {
        let path = node_path::relative(&self.folder, &to_slashes(file));
        let mut options = self.options.clone();
        for entry in &self.overrides {
            if entry.applies_to(&path) {
                options.extend(entry.options.clone());
            }
        }
        options
    }
}

impl Override {
    fn new(mut value: Value) -> Self {
        let globs = |value: Option<&Value>| match value {
            Some(Value::Array(globs)) => {
                globs.iter().filter_map(Value::as_str).map(OverrideGlob::new).collect()
            }
            Some(Value::String(glob)) => vec![OverrideGlob::new(glob)],
            _ => vec![],
        };
        Self {
            files: globs(value.get("files")),
            exclude_files: globs(value.get("excludeFiles")),
            options: match value.get_mut("options").map(Value::take) {
                Some(Value::Object(options)) => options,
                _ => Options::new(),
            },
        }
    }

    /// `pathMatchesGlobs(filePath, patterns, excludedPatterns)`
    fn applies_to(&self, path: &str) -> bool {
        // Patterns without a slash look at the name only, and so do the excluded ones beside them.
        // An excluded pattern with a slash has no effect there.
        [true, false].into_iter().any(|by_name| {
            self.files.iter().any(|glob| glob.has_slash != by_name && glob.is_match(path, by_name))
                && !self.exclude_files.iter().any(|glob| glob.is_match(path, by_name))
        })
    }
}

/// A pattern of `overrides`, which Prettier hands to the npm package `micromatch`.
#[derive(Debug)]
struct OverrideGlob {
    pattern: String,
    has_slash: bool,
    is_negated: bool,
    globs: Vec<Minimatch>,
}

impl OverrideGlob {
    fn new(pattern: &str) -> Self {
        let mut glob = pattern.strip_prefix("./").unwrap_or(pattern);
        let mut is_negated = false;
        // `!(a|b)` is a group and not a negated pattern here, other than in `minimatch`
        while let Some(rest) = glob.strip_prefix('!').filter(|rest| !rest.starts_with('(')) {
            is_negated = !is_negated;
            glob = rest;
        }
        let options =
            GlobOptions { dot: true, nocomment: true, nonegate: true, ..GlobOptions::default() };
        let mut globs = vec![Minimatch::version_11(glob, options)];
        // `micromatch` also takes brackets as they are, as in the folder `[id]` of a Next.js route
        if glob.contains('[') && !glob.contains('\\') {
            let literal = glob.cow_replace('[', r"\[").cow_replace(']', r"\]").into_owned();
            globs.push(Minimatch::version_11(&literal, options));
        }
        Self { pattern: pattern.to_string(), has_slash: pattern.contains('/'), is_negated, globs }
    }

    /// `micromatch.isMatch(path, pattern, { basename, dot: true })`
    fn is_match(&self, path: &str, by_name: bool) -> bool {
        let text = if by_name { node_path::basename(path) } else { path };
        path == self.pattern || self.globs.iter().any(|glob| glob.matches(text)) != self.is_negated
    }
}

/// Reads a config in the format that its name stands for.
///
/// The error continues a sentence that starts with the name of the file.
fn read_value(file: &Path) -> Result<Value, String> {
    let content = fs::read(file).map_err(|error| format!("cannot be read: {error}"))?;
    let content = String::from_utf8_lossy(&content);
    let content = content.strip_prefix('\u{feff}').unwrap_or(&content);
    let is_broken = |error: String| format!("is broken: {error}");
    match file.extension().unwrap_or_default().to_str().unwrap_or_default() {
        "json" => serde_json::from_str(content).map_err(|error| is_broken(error.to_string())),
        "json5" => parse_json5(content).map_err(is_broken),
        "toml" => toml::from_str(content).map_err(|error| is_broken(error.message().to_string())),
        // `.prettierrc` is YAML, which JSON is a part of
        "" | "yaml" | "yml" => parse_yaml(content).map_err(is_broken),
        _ => {
            Err("is JavaScript, which Oxlint does not run. Write it as JSON, YAML or TOML"
                .to_string())
        }
    }
}

/// Reads a config that lives in an npm package, if the package holds plain JSON.
fn load_shared_config(file: &Path, package: &str) -> Result<Value, String> {
    let resolver = Resolver::new(ResolveOptions {
        condition_names: vec!["node".into(), "require".into(), "default".into()],
        extensions: vec![".js".into(), ".json".into()],
        ..ResolveOptions::default()
    });
    let found = resolver
        .resolve(file.parent().unwrap_or(file), package)
        .map_err(|_| "is not installed".to_string())?;
    read_value(found.path())
}

fn parse_yaml(content: &str) -> Result<Value, String> {
    // Most files hold JSON, which reads faster
    if let Ok(value) = serde_json::from_str(content) {
        return Ok(value);
    }
    let documents = Yaml::load_from_str(content).map_err(|error| error.to_string())?;
    match documents.as_slice() {
        [] => Ok(Value::Null),
        [document] => Ok(yaml_to_json(document)),
        _ => Err("it holds several documents".to_string()),
    }
}

fn yaml_to_json(node: &Yaml<'_>) -> Value {
    match node {
        Yaml::Value(Scalar::Boolean(value)) => (*value).into(),
        Yaml::Value(Scalar::Integer(value)) => (*value).into(),
        Yaml::Value(Scalar::FloatingPoint(value)) => number(value.into_inner()),
        Yaml::Value(Scalar::String(value)) => value.to_string().into(),
        Yaml::Sequence(items) => items.iter().map(yaml_to_json).collect(),
        Yaml::Mapping(entries) => entries
            .iter()
            .map(|(key, value)| {
                let key = match yaml_to_json(key) {
                    Value::String(key) => key,
                    key => key.to_string(),
                };
                (key, yaml_to_json(value))
            })
            .collect::<Options>()
            .into(),
        Yaml::Tagged(_, node) => yaml_to_json(node),
        _ => Value::Null,
    }
}

/// A number as JavaScript has it, where `2.0` is `2`.
#[expect(clippy::cast_possible_truncation, reason = "checked to be a whole number")]
fn number(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        (value as i64).into()
    } else {
        Number::from_f64(value).map_or(Value::Null, Value::Number)
    }
}

/// Reads JSON5 with the JavaScript parser, because every JSON5 value is an expression.
fn parse_json5(content: &str) -> Result<Value, String> {
    let allocator = Allocator::default();
    let parsed = Source::from_strs(["(", content, "\n)"], SourceType::mjs(), &allocator).parse();
    if let Some(error) = parsed.diagnostics.into_iter().next() {
        return Err(error.message.to_string());
    }
    match parsed.program.body.as_slice() {
        [Statement::ExpressionStatement(statement)] => json5_value(&statement.expression),
        _ => None,
    }
    .ok_or_else(|| "it holds more than plain values".to_string())
}

fn json5_value(expression: &Expression<'_>) -> Option<Value> {
    Some(match expression.without_parentheses() {
        Expression::NullLiteral(_) => Value::Null,
        Expression::BooleanLiteral(literal) => literal.value.into(),
        Expression::StringLiteral(literal) => js_text(literal.value).into_owned().into(),
        Expression::NumericLiteral(literal) => number(literal.value),
        Expression::UnaryExpression(unary) if unary.operator == UnaryOperator::UnaryNegation => {
            number(-json5_value(&unary.argument)?.as_f64()?)
        }
        Expression::UnaryExpression(unary) if unary.operator == UnaryOperator::UnaryPlus => {
            json5_value(&unary.argument).filter(Value::is_number)?
        }
        Expression::ArrayExpression(array) => array
            .elements
            .iter()
            .map(|element| element.as_expression().and_then(json5_value))
            .collect::<Option<Vec<_>>>()?
            .into(),
        Expression::ObjectExpression(object) => object
            .properties
            .iter()
            .map(|property| match property {
                ObjectPropertyKind::ObjectProperty(property) if !property.shorthand => {
                    let key = match &property.key {
                        PropertyKey::StaticIdentifier(name) => name.name.to_string(),
                        PropertyKey::StaticStringLiteral(name) => js_text(name.value).into_owned(),
                        _ => return None,
                    };
                    Some((key, json5_value(&property.value)?))
                }
                _ => None,
            })
            .collect::<Option<Options>>()?
            .into(),
        _ => return None,
    })
}

/// A parsed `.editorconfig`, as the npm package `editorconfig` reads it.
#[derive(Debug)]
struct EditorConfig {
    is_root: bool,
    sections: Vec<(Minimatch, Options)>,
}

impl EditorConfig {
    /// @param `folder` - Where the file is, which its globs start from.
    fn parse(content: &str, folder: &str) -> Self {
        // The original goes on without any of the file if one line of it is broken
        let sections = parse_ini(content).unwrap_or_else(|| vec![(None, vec![])]);
        let is_root = normalize_properties(&sections[0].1).get("root").is_some_and(is_truthy);
        let sections = sections
            .iter()
            .filter_map(|(name, body)| {
                let glob = section_glob(folder, name.as_deref()?)?;
                Some((glob, normalize_properties(body)))
            })
            .collect();
        Self { is_root, sections }
    }
}

type Section = (Option<String>, Vec<(String, String)>);

/// @returns The part in front of the first section, then each section. `None` if a line is broken.
fn parse_ini(content: &str) -> Option<Vec<Section>> {
    let mut sections: Vec<Section> = vec![(None, vec![])];
    let mut current = 0;
    for line in content.split(['\n', '\r']) {
        let line = line.trim();
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        if let Some(name) = line.strip_prefix('[') {
            let name = name.strip_suffix(']')?;
            // A section that comes twice adds to the first one, at its place
            let known = sections.iter().position(|(known, _)| known.as_deref() == Some(name));
            current = known.unwrap_or(sections.len());
            if known.is_none() {
                sections.push((Some(name.to_string()), vec![]));
            }
            continue;
        }
        let (key, value) = line.split_once('=')?;
        let (key, value) = (key.trim(), value.trim().to_string());
        let body = &mut sections[current].1;
        // The same key keeps its first place, which counts beside one in another casing
        match body.iter_mut().find(|(known, _)| known == key) {
            Some((_, known)) => *known = value,
            None => body.push((key.to_string(), value)),
        }
    }
    Some(sections)
}

/// `normalizeProps(options)`
fn normalize_properties(body: &[(String, String)]) -> Options {
    const KNOWN: [&str; 6] = [
        "charset",
        "end_of_line",
        "indent_size",
        "indent_style",
        "insert_final_newline",
        "trim_trailing_whitespace",
    ];
    body.iter()
        .map(|(key, text)| {
            let key = key.cow_to_lowercase().into_owned();
            let value = match serde_json::from_str::<Value>(text) {
                Ok(Value::Null) => text.clone().into(),
                Ok(Value::Number(value)) => number(value.as_f64().unwrap_or_default()),
                Ok(value) => value,
                Err(_) if KNOWN.contains(&&*key) => text.cow_to_lowercase().into(),
                Err(_) => text.clone().into(),
            };
            (key, value)
        })
        .collect()
}

/// `buildSectionGlob(pathPrefix, name)`
fn section_glob(folder: &str, name: &str) -> Option<Minimatch> {
    let is_parent = |part: &str| part.chars().filter(|char| *char != '\\').eq("..".chars());
    if name.is_empty() || name.split('/').any(is_parent) {
        return None;
    }
    let glob = match name.find('/') {
        None => format!("**/{name}"),
        Some(0) => name[1..].to_string(),
        Some(_) => name.to_string(),
    };
    let glob = glob.cow_replace(r"\\", r"\\\\").cow_replace("**", "{*,**/**/**}").into_owned();
    let mut prefix = String::with_capacity(folder.len());
    for (index, char) in folder.chars().enumerate() {
        if matches!(char, '?' | '*' | '(' | ')' | '[' | ']') || (index == 0 && char == '#') {
            prefix.extend(['[', char, ']']);
        } else {
            prefix.push(char);
        }
    }
    let options = GlobOptions { dot: true, match_base: true, ..GlobOptions::default() };
    Some(Minimatch::version_11(&format!("{prefix}/{glob}"), options))
}

/// `editorConfigToPrettier(editorConfig)`, after the last step of `editorconfig.parse`.
fn editor_config_to_prettier(mut found: Options) -> Options {
    let is_tab = |found: &Options, key: &str| found.get(key).is_some_and(|value| value == "tab");
    if is_tab(&found, "indent_style") && !found.contains_key("indent_size") {
        found.insert("indent_size".to_string(), "tab".into());
    }
    if let Some(size) = found.get("indent_size")
        && !found.contains_key("tab_width")
        && size != "tab"
    {
        found.insert("tab_width".to_string(), size.clone());
    }
    if is_tab(&found, "indent_size")
        && let Some(width) = found.get("tab_width")
    {
        found.insert("indent_size".to_string(), width.clone());
    }

    let positive =
        |key: &str| found.get(key).filter(|value| value.as_u64().is_some_and(|it| it > 0));
    let mut options = Options::new();
    let mut set = |key: &str, value: Value| options.insert(key.to_string(), value);
    let uses_spaces = found.get("indent_style").is_some_and(|value| value == "space");
    if uses_spaces {
        set("useTabs", false.into());
    } else if is_tab(&found, "indent_style") || is_tab(&found, "indent_size") {
        set("useTabs", true.into());
    }
    if let Some(size) = positive("indent_size").filter(|_| uses_spaces) {
        set("tabWidth", size.clone());
    } else if let Some(width) = positive("tab_width") {
        set("tabWidth", width.clone());
    }
    if found.get("max_line_length").is_some_and(|value| value == "off") {
        // Stands for `Infinity`, which JSON does not have
        set("printWidth", u32::MAX.into());
    } else if let Some(width) = positive("max_line_length") {
        set("printWidth", width.clone());
    }
    match found.get("quote_type").and_then(Value::as_str) {
        Some("single") => _ = set("singleQuote", true.into()),
        Some("double") => _ = set("singleQuote", false.into()),
        _ => {}
    }
    if let Some(ending @ ("lf" | "crlf" | "cr")) = found.get("end_of_line").and_then(Value::as_str)
    {
        set("endOfLine", ending.into());
    }
    options
}

#[cfg(test)]
mod test {
    use serde::Deserialize;

    use super::*;

    #[derive(Deserialize)]
    struct Case {
        /// Content by path.
        files: FxHashMap<String, String>,
        file: String,
        /// The second argument of `getFileInfo`.
        settings: Options,
        #[serde(default)]
        options: Option<Options>,
        /// Prettier throws, because the config is not valid.
        #[serde(default)]
        broken: bool,
        ignored: bool,
    }

    /// `tasks/eslint_parity/record-prettier-config.mjs` writes what Prettier finds in random projects.
    /// `PRETTIER_CONFIG_CASES` names another file of that form.
    #[test]
    fn options_match_what_prettier_finds() {
        // Arrange
        let recorded = std::env::var("PRETTIER_CONFIG_CASES").unwrap_or_else(|_| {
            format!("{}/eslint_parity_files/prettier-config.jsonl", env!("CARGO_MANIFEST_DIR"))
        });
        let recorded = fs::read_to_string(recorded).unwrap();
        let root = std::env::temp_dir().join(format!("oxc-prettier-config-{}", std::process::id()));

        // Act
        let mut wrong = vec![];
        for (index, line) in recorded.lines().enumerate() {
            let case: Case = serde_json::from_str(line).unwrap();
            let folder = root.join(index.to_string());
            fs::create_dir_all(folder.join(".git")).unwrap();
            for (name, content) in &case.files {
                let path = folder.join(name);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, content).unwrap();
            }
            let configs = PrettierConfigs::default();
            let file = folder.join(&case.file);
            let options = configs.resolve(&file);
            let is_same = match &options {
                Ok(options) => !case.broken && *options == case.options.unwrap_or_default(),
                Err(_) => case.broken,
            };
            if !is_same {
                wrong.push(format!("{line}\n  got {options:?}"));
            }
            let ignored = configs.is_ignored(&file, &folder, &case.settings);
            if ignored != Ok(case.ignored) {
                wrong.push(format!("{line}\n  got ignored {ignored:?}"));
            }
        }
        fs::remove_dir_all(root).unwrap();

        // Assert
        assert!(recorded.lines().count() >= 400);
        wrong.sort_by_key(String::len);
        wrong.truncate(5);
        assert!(wrong.is_empty(), "wrong options:\n{}", wrong.join("\n"));
    }
}
