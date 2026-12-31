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
use oxc_span::{GetSpan, SourceType};

use super::{
    js_text::{js_text, js_trim},
    minimatch::{GlobOptions, Minimatch},
    node_ignore::NodeIgnore,
    node_path,
    picomatch::Picomatch,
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
        let path_of =
            |path: &Value| path.as_str().filter(|path| !path.is_empty()).map(|path| cwd.join(path));
        let ignore_files = match options.get("ignorePath") {
            None => vec![Some(cwd.join(".prettierignore"))],
            Some(Value::Array(paths)) if !paths.is_empty() => paths.iter().map(path_of).collect(),
            Some(path) => vec![path_of(path)],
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

pub fn is_truthy(value: &Value) -> bool {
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
    /// The patterns without a slash, which look at the name of a file only.
    names: Vec<Picomatch>,
    paths: Vec<Picomatch>,
    excluded: Vec<Picomatch>,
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
            // An empty file
            value if !is_truthy(&value) => Options::new().into(),
            // The name of a package that holds the config
            Value::String(package) => load_shared_config(file, &package).map_err(|reason| {
                format!("the config `{package}` that `{shown}` names {reason}")
            })?,
            value => value,
        };
        let mut options = match value {
            Value::Object(options) => options,
            Value::Array(_) => Options::new(),
            _ => return Err(format!("`{shown}` has to hold an object").into()),
        };
        options.remove("$schema");
        let overrides: Option<Vec<Override>> = match options.remove("overrides") {
            Some(Value::Array(overrides)) => overrides.into_iter().map(Override::new).collect(),
            Some(value) if is_truthy(&value) => None,
            _ => Some(vec![]),
        };
        let overrides = overrides.ok_or_else(|| {
            format!("`{shown}` has `overrides` that are no list of objects with globs in `files`")
        })?;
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
    /// # Returns
    /// `None` if Prettier throws, because a glob is empty, missing or no text.
    fn new(mut value: Value) -> Option<Self> {
        let files = value.get("files")?;
        let (mut names, mut paths, mut excluded) = (vec![], vec![], vec![]);
        for file in files.as_array().map_or(std::slice::from_ref(files), Vec::as_slice) {
            let has_slash = file.as_str().is_some_and(|glob| glob.contains('/'));
            add_globs(file, if has_slash { &mut paths } else { &mut names })?;
        }
        if let Some(files) = value.get("excludeFiles").filter(|files| is_truthy(files)) {
            add_globs(files, &mut excluded)?;
        }
        let options = match value.get_mut("options").map(Value::take) {
            Some(Value::Object(options)) => options,
            _ => Options::new(),
        };
        Some(Self { names, paths, excluded, options })
    }

    /// `pathMatchesGlobs(filePath, patterns, excludedPatterns)`
    fn applies_to(&self, path: &str) -> bool {
        // An excluded pattern with a slash has no effect beside a pattern without one
        [(&self.names, true), (&self.paths, false)].into_iter().any(|(globs, by_name)| {
            let is_match = |glob: &Picomatch| glob.is_match(path, by_name);
            globs.iter().any(is_match) && !self.excluded.iter().any(is_match)
        })
    }
}

/// Adds a glob, or the globs of a list, which can have lists in it.
fn add_globs(value: &Value, globs: &mut Vec<Picomatch>) -> Option<()> {
    match value {
        Value::String(glob) => globs.push(Picomatch::new(glob)?),
        Value::Array(items) => return items.iter().try_for_each(|item| add_globs(item, globs)),
        _ => return None,
    }
    Some(())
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
        "toml" => match toml::from_str(content) {
            Ok(value) => Ok(toml_to_json(value)),
            Err(error) => Err(is_broken(error.message().to_string())),
        },
        // `.prettierrc` is YAML, which JSON is a part of
        "" | "yaml" | "yml" => parse_yaml(content).map_err(is_broken),
        _ => Err(IS_JAVASCRIPT.to_string()),
    }
}

const IS_JAVASCRIPT: &str =
    "is JavaScript, which Oxlint does not run. Write it as JSON, YAML or TOML";

/// Reads a config that lives in an npm package, if the package holds plain JSON.
fn load_shared_config(file: &Path, package: &str) -> Result<Value, String> {
    let resolver = Resolver::new(ResolveOptions {
        condition_names: vec!["node".into(), "require".into(), "default".into()],
        ..ResolveOptions::default()
    });
    let found = resolver
        .resolve(file.parent().unwrap_or(file), package)
        .map_err(|_| "is not installed".to_string())?;
    // Node.js runs a file with any other extension as JavaScript
    if found.path().extension().is_some_and(|extension| extension == "json") {
        read_value(found.path())
    } else {
        Err(IS_JAVASCRIPT.to_string())
    }
}

fn parse_yaml(content: &str) -> Result<Value, String> {
    // `saphyr` accepts a tab in front of the first key
    let mut lines = content.lines().map(|line| line.split_at(line.len() - line.trim_start().len()));
    let first = lines.find(|(_, text)| !text.is_empty() && !text.starts_with('#'));
    if first.is_some_and(|(indent, text)| indent.contains('\t') && !text.starts_with(['{', '['])) {
        return Err("a tab cannot indent a key".to_string());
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
            // No option has a name that is not a text
            .filter_map(|(key, value)| Some((key.as_str()?.to_string(), yaml_to_json(value))))
            .collect::<Options>()
            .into(),
        Yaml::Tagged(_, node) => yaml_to_json(node),
        _ => Value::Null,
    }
}

fn toml_to_json(value: toml::Value) -> Value {
    match value {
        toml::Value::Boolean(value) => value.into(),
        toml::Value::Integer(value) => value.into(),
        toml::Value::Float(value) => number(value),
        toml::Value::String(value) => value.into(),
        // A `Date` in JavaScript, which no option takes
        toml::Value::Datetime(_) => Options::new().into(),
        toml::Value::Array(items) => items.into_iter().map(toml_to_json).collect(),
        toml::Value::Table(entries) => {
            let entries = entries.into_iter().map(|(key, value)| (key, toml_to_json(value)));
            entries.collect::<Options>().into()
        }
    }
}

/// Stands for `Infinity`, which JSON does not have.
const INFINITY: u32 = u32::MAX;

/// A number as JavaScript has it, where `2.0` is `2`. One over `Number.MAX_SAFE_INTEGER` is no whole
/// number for Prettier.
#[expect(clippy::cast_possible_truncation, reason = "checked to be a whole number")]
fn number(value: f64) -> Value {
    if value == f64::INFINITY {
        INFINITY.into()
    } else if value.fract() == 0.0 && value.abs() < 9_007_199_254_740_992.0 {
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
        [Statement::ExpressionStatement(statement)] => match &statement.expression {
            Expression::ParenthesizedExpression(value) => json5_value(&value.expression),
            _ => None,
        },
        _ => None,
    }
    .ok_or_else(|| "it holds more than plain values".to_string())
}

fn json5_value(expression: &Expression<'_>) -> Option<Value> {
    Some(match expression {
        Expression::NullLiteral(_) => Value::Null,
        Expression::BooleanLiteral(literal) => literal.value.into(),
        Expression::StringLiteral(literal) => js_text(literal.value).into_owned().into(),
        Expression::UnaryExpression(unary)
            // `- 1` is not valid
            if unary.argument.span().start == unary.span.start + 1 =>
        {
            let value = json5_number(&unary.argument)?;
            number(match unary.operator {
                UnaryOperator::UnaryNegation => -value,
                UnaryOperator::UnaryPlus => value,
                _ => return None,
            })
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
        expression => number(json5_number(expression)?),
    })
}

/// A number without a sign.
fn json5_number(expression: &Expression<'_>) -> Option<f64> {
    match expression {
        Expression::Identifier(name) if name.name == "Infinity" => Some(f64::INFINITY),
        Expression::Identifier(name) if name.name == "NaN" => Some(f64::NAN),
        Expression::NumericLiteral(literal) => {
            // JSON5 knows none of `010`, `0b11`, `0o7` and `1_000`
            let raw = literal.raw?;
            let is_known = match raw.as_bytes() {
                [b'0', next, ..] => matches!(next, b'x' | b'X' | b'.' | b'e' | b'E'),
                _ => true,
            };
            (is_known && !raw.contains('_')).then_some(literal.value)
        }
        _ => None,
    }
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
        let entries = parse_ini(content).unwrap_or_default();
        let mut head = vec![];
        let mut sections = vec![];
        for (name, entry) in entries {
            match entry {
                Entry::Text(value) => head.push((name, value)),
                Entry::Section(body) => sections.extend(
                    section_glob(folder, &name).map(|glob| (glob, normalize_properties(&body))),
                ),
            }
        }
        Self { is_root: normalize_properties(&head).get("root").is_some_and(is_truthy), sections }
    }
}

type Body = Vec<(String, String)>;

/// What a name at the top of an `.editorconfig` stands for.
#[derive(Debug)]
enum Entry {
    /// The value of a key in front of the first section.
    Text(String),
    Section(Body),
}

/// @returns `None` if a line is broken.
fn parse_ini(content: &str) -> Option<Vec<(String, Entry)>> {
    let mut entries: Vec<(String, Entry)> = vec![];
    let mut section = None;
    for line in content.split(['\n', '\r']) {
        let line = js_trim(line);
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        if let Some(name) = line.strip_prefix('[') {
            let name = name.strip_suffix(']')?;
            // A section that comes twice adds to the first one, at its place
            let is_known = |(known, entry): &(String, Entry)| {
                known == name && matches!(entry, Entry::Section(_))
            };
            if !entries.iter().any(is_known) {
                set(&mut entries, name.to_string(), Entry::Section(vec![]));
            }
            section = entries.iter().position(is_known);
            continue;
        }
        let (key, value) = line.split_once('=')?;
        let (key, value) = (js_trim(key).to_string(), js_trim(value).to_string());
        // The same key keeps its first place, which counts beside one in another casing
        match section.map(|at| &mut entries[at].1) {
            Some(Entry::Section(body)) => set(body, key, value),
            _ => set(&mut entries, key, Entry::Text(value)),
        }
    }
    Some(entries)
}

/// Sets a key at its place, or adds it.
fn set<T>(entries: &mut Vec<(String, T)>, key: String, value: T) {
    match entries.iter_mut().find(|(known, _)| *known == key) {
        Some((_, known)) => *known = value,
        None => entries.push((key, value)),
    }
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
    if name.is_empty() || name.split('/').any(|part| part == "..") {
        return None;
    }
    let glob = match name.find('/') {
        None => format!("**/{name}"),
        Some(0) => name[1..].to_string(),
        Some(_) => name.to_string(),
    };
    let glob = glob.cow_replace(r"\\", r"\\\\").cow_replace("**", "{*,**/**/**}").into_owned();
    let mut prefix = String::with_capacity(folder.len());
    for char in folder.chars() {
        if matches!(char, '?' | '*' | '(' | ')' | '[' | ']') {
            prefix.extend(['[', char, ']']);
        } else {
            prefix.push(char);
        }
    }
    let options = GlobOptions { dot: true, ..GlobOptions::default() };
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
        set("printWidth", INFINITY.into());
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

    #[test]
    fn test() {
        crate::eslint_parity::port_cases::test("prettier_config");
    }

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
