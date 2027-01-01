//! `settings` of `eslint-plugin-import` and `eslint-plugin-import-x`.

use std::{
    sync::{Arc, LazyLock, OnceLock},
    time::{Duration, Instant},
};

use papaya::HashMap;
use rustc_hash::{FxBuildHasher, FxHashSet};
use serde_json::{Map, Value};

use crate::context::LintContext;

use super::{
    ecma_regex::EcmaRegex,
    import::Original,
    import_export_map::ExportMap,
    import_groups::Groups,
    import_module::ModuleCache,
    import_module_info::ModuleInfo,
    import_resolve::{Answers, Resolved, Resolvers},
    import_tsconfig::{self, TsconfigOptions},
    import_usage::UsageCache,
};

/// The settings of one original, read once for all files that share them.
pub struct ImportSettings {
    /// Folder that relative paths in options and settings start from.
    pub cwd: String,
    /// `core-modules`: names that count as built in.
    pub core_modules: Vec<String>,
    /// `external-module-folders`
    pub external_module_folders: Vec<String>,
    /// `internal-regex`: names that count as internal.
    pub internal_regex: Option<EcmaRegex>,
    /// `extensions`, and those of `parsers`. Rules only read files with one of these.
    pub extensions: Vec<String>,
    /// `ignore`: paths that rules do not read.
    pub ignore: Vec<EcmaRegex>,
    /// `parsers`: names of parsers with the extensions that they read.
    pub parsers: Vec<(String, Vec<String>)>,
    /// `languageOptions.parser`: the parser of the linted file, which reads imported files too.
    pub parser: Option<String>,
    /// `docstyle`: the kinds of comments that can hold `@deprecated`.
    pub docstyle: Vec<String>,
    /// `node-version`, for `enforce-node-protocol-usage`.
    pub node_version: Option<String>,
    pub resolvers: Resolvers,
    /// Answers for a folder and a specifier. They hold for `cache.lifetime`.
    pub resolved: HashMap<(String, String), (Instant, Resolved), FxBuildHasher>,
    /// Whether a path has the casing of the file on disk, for the strict check and the other one.
    pub casing: HashMap<(String, bool), (Instant, bool), FxBuildHasher>,
    pub cache_lifetime: Duration,
    /// Files that rules of `eslint-plugin-import` have read, and those of `eslint-plugin-import-x`.
    pub export_maps: ModuleCache<ExportMap>,
    pub module_infos: ModuleCache<ModuleInfo>,
    /// Files that import each other, for `no-cycle`, by path and by whether the linted file is
    /// TypeScript. Its parser reads the other files too, and may find other imports in them.
    pub groups: HashMap<(String, bool), Arc<Groups>, FxBuildHasher>,
    /// Which exports other files use, for `no-unused-modules`.
    pub usages: UsageCache,
    original: Original,
    tsconfig: OnceLock<TsconfigOptions>,
    /// `languageOptions.parserOptions.tsconfigRootDir`
    tsconfig_folder: Option<String>,
    /// The builds that run recorded cases set this, no config can.
    pub is_recorded_case: bool,
    /// A recorded case of a test that hides every `package.json`.
    pub hides_package_json: bool,
}

type Cache = HashMap<(Original, String), Arc<ImportSettings>, FxBuildHasher>;

/// Most projects have one entry per original here. An override with its own `settings` adds more.
static CACHE: LazyLock<Cache> = LazyLock::new(Cache::default);

fn strings(value: Option<&Value>) -> Option<Vec<String>> {
    let items = value?.as_array()?;
    Some(items.iter().filter_map(Value::as_str).map(ToString::to_string).collect())
}

impl ImportSettings {
    /// Gives the settings that apply to the linted file.
    pub fn of(ctx: &LintContext<'_>, original: Original) -> Arc<Self> {
        static EMPTY: LazyLock<Map<String, Value>> = LazyLock::new(Map::new);
        let settings = ctx.settings().json.as_ref().unwrap_or(&EMPTY);
        let cwd = ctx.cwd().to_string_lossy();
        let mut key = cwd.to_string();
        for (name, value) in settings {
            // `eslintParityCase` is only there in the builds that run recorded cases
            if name.starts_with("import")
                || matches!(name.as_str(), "eslintParityCase" | "languageOptions")
            {
                key.push_str(name);
                key.push_str(&value.to_string());
            }
        }
        let cache = CACHE.pin();
        if let Some(found) = cache.get(&(original, key.clone())) {
            return Arc::clone(found);
        }
        let created = Arc::new(Self::read(settings, &cwd, original));
        cache.insert((original, key), Arc::clone(&created));
        created
    }

    pub fn read(settings: &Map<String, Value>, cwd: &str, original: Original) -> Self {
        let get = |name: &str| settings.get(&format!("{}/{name}", original.settings_prefix()));
        let case = case_settings(settings);
        let mut extensions = strings(get("extensions"))
            .unwrap_or_else(|| [".js", ".mjs", ".cjs"].map(ToString::to_string).to_vec());
        for parser in get("parsers").and_then(Value::as_object).into_iter().flat_map(Map::values) {
            extensions.extend(strings(Some(parser)).unwrap_or_default());
        }
        let mut seen = FxHashSet::default();
        extensions.retain(|extension| seen.insert(extension.clone()));
        let regex = |pattern: &str| EcmaRegex::new(pattern, "").ok();
        let lifetime = get("cache").and_then(|cache| cache.get("lifetime"));
        Self {
            core_modules: strings(get("core-modules")).unwrap_or_default(),
            external_module_folders: strings(get("external-module-folders"))
                .unwrap_or_else(|| vec!["node_modules".to_string()]),
            internal_regex: get("internal-regex")
                .and_then(Value::as_str)
                .filter(|pattern| !pattern.is_empty())
                .and_then(regex),
            extensions,
            ignore: strings(get("ignore"))
                .unwrap_or_default()
                .iter()
                .filter_map(|pattern| regex(pattern))
                .collect(),
            parsers: get("parsers")
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
                .map(|(name, extensions)| {
                    (name.clone(), strings(Some(extensions)).unwrap_or_default())
                })
                .collect(),
            parser: settings
                .get("languageOptions")
                .and_then(|options| options.get("parser")?.as_str())
                .map(ToString::to_string),
            docstyle: strings(get("docstyle")).unwrap_or_else(|| vec!["jsdoc".to_string()]),
            node_version: get("node-version").and_then(Value::as_str).map(ToString::to_string),
            resolvers: Resolvers::read(
                settings,
                original,
                cwd,
                case.and_then(|case| Answers::read(case.get("resolved")?)),
            ),
            resolved: HashMap::default(),
            casing: HashMap::default(),
            cache_lifetime: match lifetime {
                // `∞` and `Infinity` are no numbers
                Some(lifetime) => lifetime.as_f64().map_or(Duration::MAX, |seconds| {
                    Duration::try_from_secs_f64(seconds.max(0.0)).unwrap_or(Duration::MAX)
                }),
                None => Duration::from_secs(30),
            },
            is_recorded_case: case.is_some(),
            hides_package_json: case
                .and_then(|case| case.get("hidesPackageJson")?.as_bool())
                .unwrap_or_default(),
            cwd: cwd.to_string(),
            export_maps: ModuleCache::default(),
            module_infos: ModuleCache::default(),
            groups: HashMap::default(),
            usages: HashMap::default(),
            original,
            tsconfig: OnceLock::new(),
            tsconfig_folder: settings
                .get("languageOptions")
                .and_then(|options| options.get("parserOptions")?.get("tsconfigRootDir")?.as_str())
                .map(ToString::to_string),
        }
    }

    /// The TypeScript options of the project.
    pub fn tsconfig(&self) -> TsconfigOptions {
        *self.tsconfig.get_or_init(|| {
            let folder = self.tsconfig_folder.as_ref().unwrap_or(&self.cwd);
            import_tsconfig::read(folder, self.original)
        })
    }

    /// Whether rules may read this file, which the originals call `hasValidExtension`.
    pub fn has_valid_extension(&self, path: &str) -> bool {
        let extension = super::node_path::extname(path);
        self.extensions.iter().any(|valid| valid == extension)
    }

    /// Whether `ignore` keeps rules from reading this file.
    pub fn is_ignored(&self, path: &str) -> bool {
        !self.has_valid_extension(path)
            || self.ignore.iter().any(|pattern| pattern.is_match(self.shown_path(path)))
    }

    /// A path as the originals have it.
    ///
    /// `resolve` finds `src/a.js` for `a` with the option `paths: ["src"]`, and not the whole path of
    /// the file. Rules that compare paths take these two for different files. Here such a path is
    /// `/project/././src/a.js`, so that it works in every folder and still differs from the whole path.
    pub fn shown_path<'p>(&self, path: &'p str) -> &'p str {
        let inside = path.strip_prefix(self.cwd.as_str());
        inside.and_then(|path| path.strip_prefix("/././")).unwrap_or(path)
    }
}

/// What a recorded case tells the rules about its setup. No user config can change it.
#[cfg_attr(
    not(any(test, feature = "eslint_parity_cases")),
    expect(unused_variables, clippy::missing_const_for_fn, reason = "only recorded cases read it")
)]
fn case_settings(settings: &Map<String, Value>) -> Option<&Value> {
    #[cfg(any(test, feature = "eslint_parity_cases"))]
    return settings.get("eslintParityCase");
    #[cfg(not(any(test, feature = "eslint_parity_cases")))]
    None
}
