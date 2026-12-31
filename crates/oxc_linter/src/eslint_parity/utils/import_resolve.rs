//! Import resolvers, as `eslint-plugin-import` and `eslint-plugin-import-x` configure them.
//!
//! A resolver is an npm package with JavaScript code. `node` and `typescript` are rebuilt here.
//! Any other one that is installed cannot run, so `node` answers in its place.

use std::{path::Path, sync::Arc};

use nodejs_built_in_modules::is_nodejs_builtin_module;
use oxc_resolver::{
    AliasValue, ResolveOptions, Resolver, TsconfigDiscovery, TsconfigOptions, TsconfigReferences,
};
use papaya::HashMap;
use rustc_hash::{FxBuildHasher, FxHashMap};
use serde_json::{Map, Value};

use super::{
    import::Original,
    import_file::{is_folder, may_exist, real_path},
    import_type::is_external_looking_name,
    node_path,
};

/// Where a specifier leads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolved {
    NotFound,
    /// A module that is part of Node.js, for which the originals use `null`.
    Core,
    Path(Arc<str>),
}

impl Resolved {
    pub fn path(&self) -> Option<&str> {
        if let Self::Path(path) = self { Some(path) } else { None }
    }

    /// Whether the original got a path or `null`, and not `undefined`.
    pub fn is_found(&self) -> bool {
        !matches!(self, Self::NotFound)
    }
}

/// Answers that the resolver of a recorded test gave, by folder and specifier.
///
/// The recorder asked for each file, but a resolver gives all files of a folder the same answer.
#[derive(Debug, Clone)]
pub struct Answers(FxHashMap<String, FxHashMap<String, Resolved>>);

impl Answers {
    pub fn read(value: &Value) -> Option<Self> {
        let mut folders: FxHashMap<String, FxHashMap<String, Resolved>> = FxHashMap::default();
        for (file, answers) in value.as_object()? {
            let folder = folders.entry(node_path::dirname(file).to_string()).or_default();
            for (specifier, answer) in answers.as_object().into_iter().flatten() {
                let answer =
                    answer.as_str().map_or(Resolved::Core, |path| Resolved::Path(path.into()));
                folder.insert(specifier.clone(), answer);
            }
        }
        Some(Self(folders))
    }

    fn get(&self, specifier: &str, file: &str) -> Resolved {
        self.0
            .get(node_path::dirname(file))
            .and_then(|answers| answers.get(specifier))
            .cloned()
            .unwrap_or(Resolved::NotFound)
    }
}

/// The resolvers of a config, in the order in which they get asked.
pub struct Resolvers {
    original: Original,
    list: Vec<NamedResolver>,
    /// Text of the error if the setting itself is wrong.
    error: Option<String>,
}

enum NamedResolver {
    /// `eslint-import-resolver-node`
    LegacyNode(LegacyNode),
    /// The resolver that `eslint-plugin-import-x` brings along, and `LegacyNode` after it.
    Node(Vec<Resolver>, LegacyNode),
    TypeScript(Box<TypeScript>),
    /// A resolver that this code does not know. It is an error only if nobody installed it.
    Other {
        name: String,
        /// Whether a package of the project has it, by the folder that asks.
        is_installed: HashMap<String, bool, FxBuildHasher>,
        node: LegacyNode,
    },
    Recorded(Answers),
}

impl Resolvers {
    pub fn read(
        settings: &Map<String, Value>,
        original: Original,
        cwd: &str,
        answers: Option<Answers>,
    ) -> Self {
        let get = |name: &str| settings.get(&format!("{}/{name}", original.settings_prefix()));
        if original == Original::ImportX
            && let Some(next) = get("resolver-next").filter(|next| is_truthy(next))
        {
            // Its resolvers are objects with a function, which no config file can hold
            if let Some(answers) = answers {
                let list = vec![NamedResolver::Recorded(answers)];
                return Self { original, list, error: None };
            }
            let first = match next {
                Value::Array(resolvers) => resolvers.first(),
                resolver => Some(resolver),
            };
            let error = first.map(|resolver| {
                let name = resolver.get("name").and_then(Value::as_str).filter(|it| !it.is_empty());
                let name = name.unwrap_or("settings['import-x/resolver-next'][0]");
                format!("{name} is not a valid import resolver for eslint-plugin-import-x!")
            });
            return Self { original, list: vec![], error };
        }

        let legacy = (original == Original::ImportX).then(|| get("resolver-legacy")).flatten();
        let configured = legacy
            .filter(|it| is_truthy(it))
            .or_else(|| get("resolver").filter(|it| is_truthy(it)));
        let mut named: Vec<(String, Value)> = vec![];
        let error = if let Some(configured) = configured {
            collect(configured, &mut named).err()
        } else {
            named.push(("node".to_string(), get("resolve").cloned().unwrap_or(Value::Null)));
            None
        };
        let list = named
            .into_iter()
            .filter(|(_, options)| original == Original::Import || options != &Value::Bool(false));
        let list = list.map(|(name, options)| {
            match name.strip_prefix("eslint-import-resolver-").unwrap_or(&name) {
                "node" => {
                    let legacy = LegacyNode::read(&options, cwd);
                    match original {
                        Original::Import => NamedResolver::LegacyNode(legacy),
                        Original::ImportX => NamedResolver::Node(import_x_node(&options), legacy),
                    }
                }
                "typescript" => {
                    NamedResolver::TypeScript(Box::new(TypeScript::read(&options, cwd)))
                }
                _ => match &answers {
                    Some(answers) => NamedResolver::Recorded(answers.clone()),
                    None => NamedResolver::Other {
                        name,
                        is_installed: HashMap::default(),
                        node: LegacyNode::read(&Value::Null, cwd),
                    },
                },
            }
        });
        Self { original, list: list.collect(), error }
    }

    /// Whether `eslint-plugin-import-x` also looks from the linted file for what an imported file
    /// asks for. It does so for packages.
    pub fn asks_linted_file(&self, specifier: &str) -> bool {
        self.original == Original::ImportX && is_external_looking_name(specifier)
    }

    /// Asks each resolver until one finds the module.
    ///
    /// @param `base_folder` - Gives the package folder of `file`, where a resolver can be a file.
    ///
    /// # Errors
    /// Returns the text after `Resolve error: ` for a resolver that does not exist.
    pub fn resolve(
        &self,
        specifier: &str,
        file: &str,
        base_folder: &dyn Fn() -> String,
    ) -> Result<Resolved, String> {
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        if self.original == Original::ImportX {
            // It loads every resolver before it asks the first one
            for resolver in &self.list {
                resolver.check_installed(file, base_folder)?;
            }
        }
        for resolver in &self.list {
            let resolved = resolver.resolve(specifier, file, base_folder)?;
            if resolved.is_found() {
                return Ok(resolved);
            }
        }
        Ok(Resolved::NotFound)
    }
}

/// Lists resolvers by name, where a later one with the same name replaces the options only.
fn collect(configured: &Value, named: &mut Vec<(String, Value)>) -> Result<(), String> {
    let mut set = |name: &str, options: Value| {
        if let Some(existing) = named.iter_mut().find(|(other, _)| other == name) {
            existing.1 = options;
        } else {
            named.push((name.to_string(), options));
        }
    };
    match configured {
        Value::String(name) => set(name, Value::Null),
        Value::Object(resolvers) => {
            for (name, options) in resolvers {
                set(name, options.clone());
            }
        }
        Value::Array(resolvers) => {
            for resolver in resolvers {
                collect(resolver, named)?;
            }
        }
        _ => return Err("invalid resolver config".to_string()),
    }
    Ok(())
}

fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::String(value) => !value.is_empty(),
        Value::Number(value) => value.as_f64() != Some(0.0),
        _ => true,
    }
}

/// Reads an option that is one text or a list of them.
fn list(value: Option<&Value>) -> Option<Vec<String>> {
    match value? {
        Value::String(item) if !item.is_empty() => Some(vec![item.clone()]),
        Value::Array(items) => {
            Some(items.iter().filter_map(Value::as_str).map(ToString::to_string).collect())
        }
        _ => None,
    }
}

impl NamedResolver {
    fn resolve(
        &self,
        specifier: &str,
        file: &str,
        base_folder: &dyn Fn() -> String,
    ) -> Result<Resolved, String> {
        Ok(match self {
            Self::LegacyNode(node) => node.resolve(specifier, file),
            Self::Node(resolvers, legacy) => {
                // `isBuiltin` of Node.js, and `data:` URLs
                if is_nodejs_builtin_module(specifier) || specifier.starts_with("data:") {
                    return Ok(Resolved::Core);
                }
                resolvers
                    .iter()
                    .map(|resolver| resolve_with(resolver, specifier, file))
                    .find(Resolved::is_found)
                    .unwrap_or_else(|| legacy.resolve(specifier, file))
            }
            Self::TypeScript(typescript) => typescript.resolve(specifier, file),
            Self::Other { node, .. } => {
                self.check_installed(file, base_folder)?;
                node.resolve(specifier, file)
            }
            Self::Recorded(answers) => answers.get(specifier, file),
        })
    }

    /// # Errors
    /// Returns the message of the originals for a resolver that nobody installed.
    fn check_installed(&self, file: &str, base_folder: &dyn Fn() -> String) -> Result<(), String> {
        let Self::Other { name, is_installed, .. } = self else { return Ok(()) };
        let folder = node_path::dirname(file).to_string();
        let is_installed = is_installed.pin();
        if *is_installed.get_or_insert_with(folder, || can_load(name, file, &base_folder())) {
            return Ok(());
        }
        Err(format!("unable to load resolver \"{name}\"."))
    }
}

/// Whether Node.js would find the package or the file of a resolver.
fn can_load(name: &str, file: &str, base_folder: &str) -> bool {
    let resolver = Resolver::new(ResolveOptions {
        condition_names: vec!["require".to_string(), "node".to_string()],
        ..ResolveOptions::default()
    });
    let package = format!("eslint-import-resolver-{name}");
    let own_file = node_path::resolve(base_folder, name);
    let folder = node_path::dirname(file);
    [package.as_str(), name, own_file.as_str()]
        .iter()
        .any(|it| resolver.resolve(folder, it).is_ok())
}

fn resolve_with(resolver: &Resolver, specifier: &str, file: &str) -> Resolved {
    let resolve = |specifier: &str, folder: &str| {
        let found = resolver.resolve(folder, specifier).ok()?;
        Some(found.full_path().to_string_lossy().into_owned())
    };
    let folder = node_path::dirname(file);
    // A resolver that follows links starts in the real folder of the file
    let real = resolver.options().symlinks.then(|| real_path(folder)).flatten();
    let Some(found) = resolve(specifier, real.as_deref().unwrap_or(folder)) else {
        return Resolved::NotFound;
    };
    // The build of the resolver that the originals use is older. It prefers `node_modules/a.js` to the
    // folder `node_modules/a`, unless the package has `exports`
    let first = module_folder(resolver, specifier, &found).and_then(|(folder, parent)| {
        let file = resolve(&format!("./{specifier}"), parent)?;
        (!Path::new(&file).starts_with(folder) && !has_exports(folder)).then_some(file)
    });
    Resolved::Path(first.unwrap_or(found).into())
}

/// The folder `node_modules/a` that the file of a package is in, and `node_modules`.
fn module_folder<'f>(
    resolver: &Resolver,
    specifier: &str,
    found: &'f str,
) -> Option<(&'f Path, &'f str)> {
    if specifier.starts_with(['.', '/', '#']) {
        return None;
    }
    let modules = &resolver.options().modules;
    Path::new(found).ancestors().skip(1).find_map(|folder| {
        let parent = folder.to_str()?.strip_suffix(specifier)?.strip_suffix('/')?;
        let holds_modules = modules.iter().any(|module| Path::new(parent).ends_with(module));
        holds_modules.then_some((folder, parent))
    })
}

fn has_exports(package: &Path) -> bool {
    let manifest = std::fs::read(package.join("package.json")).unwrap_or_default();
    let manifest = serde_json::from_slice::<Value>(&manifest).unwrap_or_default();
    manifest.get("exports").is_some_and(|exports| !exports.is_null())
}

/// Reads the options that `unrs-resolver` takes, which is a build of `oxc_resolver` for npm.
fn resolver_options(options: &Value, defaults: ResolveOptions) -> ResolveOptions {
    let get = |name: &str| options.get(name);
    let flag = |name: &str| get(name).and_then(Value::as_bool);
    let alias = |name: &str| -> Option<Vec<(String, Vec<AliasValue>)>> {
        let entries = get(name)?.as_object()?.iter().map(|(name, targets)| {
            let targets = targets.as_array().into_iter().flatten().map(|target| {
                target
                    .as_str()
                    .map_or(AliasValue::Ignore, |path| AliasValue::Path(path.to_string()))
            });
            (name.clone(), targets.collect())
        });
        Some(entries.collect())
    };
    let fields = |name: &str| -> Option<Vec<Vec<String>>> {
        Some(get(name)?.as_array()?.iter().filter_map(|field| list(Some(field))).collect())
    };
    let extension_alias = get("extensionAlias").and_then(Value::as_object).map(|aliases| {
        aliases
            .iter()
            .map(|(extension, targets)| {
                (extension.clone(), list(Some(targets)).unwrap_or_default())
            })
            .collect()
    });
    // The text `auto` does nothing, because the originals name a folder and not the file that asks
    let tsconfig = get("tsconfig")
        .and_then(|tsconfig| tsconfig.get("configFile")?.as_str())
        .map(manual_tsconfig);
    ResolveOptions {
        tsconfig: tsconfig.or(defaults.tsconfig),
        alias: alias("alias").unwrap_or(defaults.alias),
        alias_fields: fields("aliasFields").unwrap_or(defaults.alias_fields),
        condition_names: list(get("conditionNames")).unwrap_or(defaults.condition_names),
        exports_fields: fields("exportsFields").unwrap_or(defaults.exports_fields),
        imports_fields: fields("importsFields").unwrap_or(defaults.imports_fields),
        extension_alias: extension_alias.unwrap_or(defaults.extension_alias),
        extensions: list(get("extensions")).unwrap_or(defaults.extensions),
        fallback: alias("fallback").unwrap_or(defaults.fallback),
        fully_specified: flag("fullySpecified").unwrap_or(defaults.fully_specified),
        main_fields: list(get("mainFields")).unwrap_or(defaults.main_fields),
        main_files: list(get("mainFiles")).unwrap_or(defaults.main_files),
        modules: list(get("modules")).unwrap_or(defaults.modules),
        resolve_to_context: flag("resolveToContext").unwrap_or(defaults.resolve_to_context),
        prefer_relative: flag("preferRelative").unwrap_or(defaults.prefer_relative),
        prefer_absolute: flag("preferAbsolute").unwrap_or(defaults.prefer_absolute),
        roots: list(get("roots"))
            .map_or(defaults.roots, |roots| roots.into_iter().map(Into::into).collect()),
        symlinks: flag("symlinks").unwrap_or(defaults.symlinks),
        node_path: flag("nodePath").unwrap_or(defaults.node_path),
        ..ResolveOptions::default()
    }
}

fn manual_tsconfig(file: &str) -> TsconfigDiscovery {
    TsconfigDiscovery::Manual(TsconfigOptions {
        config_file: file.into(),
        references: TsconfigReferences::Auto,
    })
}

fn owned<const N: usize>(items: [&str; N]) -> Vec<String> {
    items.map(ToString::to_string).to_vec()
}

/// Builds what `createNodeResolver` of `eslint-plugin-import-x` builds for the `node` resolver.
fn import_x_node(options: &Value) -> Vec<Resolver> {
    let defaults = || ResolveOptions {
        extensions: owned([".mjs", ".cjs", ".js", ".json", ".node"]),
        condition_names: owned(["import", "require", "default"]),
        main_fields: owned(["module", "main"]),
        // The old resolver kept links, and its option still says so
        symlinks: options.get("preserveSymlinks") == Some(&Value::Bool(false)),
        ..ResolveOptions::default()
    };
    let modules = list(options.get("moduleDirectory"));
    let resolver = |modules: Vec<String>| {
        Resolver::new(resolver_options(options, ResolveOptions { modules, ..defaults() }))
    };
    let mut resolvers = vec![resolver(modules.clone().unwrap_or_else(|| owned(["node_modules"])))];
    // Folders in `paths` get a second try
    let modules = modules.unwrap_or_default();
    let mut paths = list(options.get("paths")).unwrap_or_default();
    paths.retain(|path| !modules.contains(path));
    if !paths.is_empty() {
        resolvers.push(resolver(paths));
    }
    resolvers
}

/// `eslint-import-resolver-node`, which uses the npm package `resolve`.
///
/// It knows no `exports` of a `package.json`, and prefers `module` over `main`.
struct LegacyNode {
    extensions: Vec<String>,
    module_directories: Vec<String>,
    /// Whole paths, or `/project/././src` for `src`. See `ImportSettings::shown_path`.
    paths: Vec<String>,
    preserve_symlinks: bool,
    /// `/project/././`
    relative_start: String,
}

impl LegacyNode {
    fn read(options: &Value, cwd: &str) -> Self {
        let paths = list(options.get("paths")).unwrap_or_default();
        let relative_start = format!("{cwd}/././");
        let extensions = match options.get("extensions") {
            // The package loops over the characters, and has a default of its own for no text
            Some(Value::String(text)) if text.is_empty() => owned([".js"]),
            Some(Value::String(text)) => text.chars().map(String::from).collect(),
            extensions => {
                list(extensions).unwrap_or_else(|| owned([".mjs", ".js", ".json", ".node"]))
            }
        };
        Self {
            extensions,
            module_directories: list(options.get("moduleDirectory"))
                .unwrap_or_else(|| owned(["node_modules"])),
            paths: paths
                .into_iter()
                .map(|path| {
                    if node_path::is_absolute(&path) {
                        path
                    } else {
                        format!("{relative_start}{path}")
                    }
                })
                .collect(),
            preserve_symlinks: options.get("preserveSymlinks") != Some(&Value::Bool(false)),
            relative_start,
        }
    }

    /// `path.join`, which keeps a relative path relative.
    fn join(&self, folder: &str, name: &str) -> String {
        match folder.strip_prefix(&self.relative_start) {
            Some(folder) => format!("{}{}", self.relative_start, node_path::join(folder, name)),
            None => node_path::join(folder, name),
        }
    }

    fn resolve(&self, specifier: &str, file: &str) -> Resolved {
        if is_nodejs_builtin_module(specifier) {
            return Resolved::Core;
        }
        let folder = node_path::dirname(file);
        // The package refuses to start in a folder that does not exist
        if !is_folder(folder) {
            return Resolved::NotFound;
        }
        let folder = self.real_path(folder.to_string());
        self.find(specifier, &folder)
            .map_or(Resolved::NotFound, |path| Resolved::Path(self.real_path(path).into()))
    }

    fn real_path(&self, path: String) -> String {
        if self.preserve_symlinks {
            return path;
        }
        std::fs::canonicalize(&path).map_or(path, |real| real.to_string_lossy().into_owned())
    }

    fn find(&self, specifier: &str, folder: &str) -> Option<String> {
        let is_relative = specifier == "."
            || specifier == ".."
            || ["./", "../", "/", "\\"].iter().any(|start| specifier.starts_with(start));
        if is_relative {
            let path = node_path::resolve(folder, specifier);
            // `./foo/` means the folder, even if `foo.js` is next to it
            let is_folder = matches!(specifier, "." | "..") || specifier.ends_with('/');
            return (!is_folder)
                .then(|| self.file(&path))
                .flatten()
                .or_else(|| {
                    // With a slash at the end, extensions follow it: `foo/.js`
                    is_folder.then(|| self.file(&format!("{path}/"))).flatten()
                })
                .or_else(|| self.folder(&path, &mut vec![]).ok().flatten());
        }
        let around = std::iter::successors(Some(folder), |folder| {
            (*folder != "/").then(|| node_path::dirname(folder))
        });
        let candidates = around
            .flat_map(|start| {
                self.module_directories.iter().map(move |name| node_path::resolve(start, name))
            })
            .chain(self.paths.iter().cloned());
        let stays_inside = !specifier.contains("..");
        for candidate in candidates {
            // Most folders on the way up have no packages
            if stays_inside && !is_folder(&candidate) {
                continue;
            }
            let path = self.join(&candidate, specifier);
            if !is_folder(node_path::dirname(&path)) {
                continue;
            }
            if let Some(found) = self.file(&path) {
                return Some(found);
            }
            // A `main` that leads nowhere ends the search
            if let Some(found) = self.folder(&path, &mut vec![]).ok()? {
                return Some(found);
            }
        }
        None
    }

    fn file(&self, path: &str) -> Option<String> {
        let is_file = |path: &str| may_exist(path) && Path::new(path).is_file();
        if is_file(path) && !path.ends_with('/') {
            return Some(path.to_string());
        }
        self.extensions
            .iter()
            .map(|extension| format!("{path}{extension}"))
            .find(|path| is_file(path))
    }

    /// Finds the entry point of a folder.
    ///
    /// @param `seen` - Folders on the way here. A `main` that leads back to one of them is an error,
    /// because the original overflows its stack and catches that.
    ///
    /// # Errors
    /// Returns an error if its `package.json` names a file that does not exist.
    fn folder(&self, path: &str, seen: &mut Vec<String>) -> Result<Option<String>, ()> {
        if !may_exist(path) {
            return Ok(None);
        }
        if seen.iter().any(|other| other == path) {
            return Err(());
        }
        seen.push(path.to_string());
        let manifest = std::fs::read(node_path::join(path, "package.json"))
            .ok()
            .and_then(|text| serde_json::from_slice::<Value>(&text).ok());
        let index = self.join(path, "index");
        let main = match &manifest {
            Some(manifest) => self.main_of(manifest, path)?,
            None => None,
        };
        let Some(main) = main else { return Ok(self.file(&index)) };
        let main = if matches!(main.as_str(), "." | "./") { "index" } else { &main };
        let main = node_path::resolve(path, main);
        if let Some(found) = self.file(&main) {
            return Ok(Some(found));
        }
        if let Some(found) = self.folder(&main, seen)? {
            return Ok(Some(found));
        }
        self.file(&index).map(Some).ok_or(())
    }

    /// `module` or `jsnext:main` if the file exists, and `main` otherwise.
    ///
    /// # Errors
    /// Returns an error if `main` is no text.
    fn main_of(&self, manifest: &Value, path: &str) -> Result<Option<String>, ()> {
        for field in ["module", "jsnext:main"] {
            let Some(entry) = manifest.get(field).and_then(Value::as_str) else { continue };
            let relative = entry.strip_prefix("./").unwrap_or(entry);
            if !entry.is_empty() && self.find(&format!("./{relative}"), path).is_some() {
                return Ok(Some(entry.to_string()));
            }
        }
        match manifest.get("main") {
            Some(Value::String(main)) if !main.is_empty() => Ok(Some(main.clone())),
            Some(main) if is_truthy(main) => Err(()),
            _ => Ok(None),
        }
    }
}

/// `eslint-import-resolver-typescript`
struct TypeScript {
    /// One per project. A single one has no project, or the only project.
    resolvers: Vec<(String, Resolver)>,
    always_try_types: bool,
}

impl TypeScript {
    fn read(options: &Value, cwd: &str) -> Self {
        let defaults = |tsconfig: Option<&str>| ResolveOptions {
            tsconfig: tsconfig.map(manual_tsconfig),
            condition_names: owned([
                "types",
                "import",
                "esm2020",
                "es2020",
                "es2015",
                "require",
                "node",
                "node-addons",
                "browser",
                "default",
            ]),
            extensions: owned([".ts", ".tsx", ".d.ts", ".js", ".jsx", ".json", ".node"]),
            extension_alias: [
                (".js", vec![".ts", ".tsx", ".d.ts", ".js"]),
                (".ts", vec![".ts", ".d.ts", ".js"]),
                (".jsx", vec![".tsx", ".d.ts", ".jsx"]),
                (".tsx", vec![".tsx", ".d.ts", ".jsx", ".js"]),
                (".cjs", vec![".cts", ".d.cts", ".cjs"]),
                (".cts", vec![".cts", ".d.cts", ".cjs"]),
                (".mjs", vec![".mts", ".d.mts", ".mjs"]),
                (".mts", vec![".mts", ".d.mts", ".mjs"]),
            ]
            .into_iter()
            .map(|(extension, targets)| {
                (extension.to_string(), targets.into_iter().map(ToString::to_string).collect())
            })
            .collect(),
            main_fields: owned([
                "types",
                "typings",
                "fesm2020",
                "fesm2015",
                "esm2020",
                "es2020",
                "module",
                "jsnext:main",
                "main",
            ]),
            ..ResolveOptions::default()
        };
        let file_in = |folder: &str| {
            ["tsconfig.json", "jsconfig.json"]
                .map(|name| node_path::resolve(folder, name))
                .into_iter()
                .find(|path| Path::new(path).is_file())
        };
        let named =
            options.get("tsconfig").and_then(|tsconfig| tsconfig.get("configFile")?.as_str());
        let mut projects: Vec<String> = match (named, list(options.get("project"))) {
            (Some(file), _) => vec![node_path::resolve(cwd, file)],
            (None, Some(projects)) => projects
                .iter()
                .flat_map(|project| expand_glob(cwd, project))
                .filter_map(|project| {
                    if Path::new(&project).is_file() { Some(project) } else { file_in(&project) }
                })
                .collect(),
            (None, None) => vec![],
        };
        if projects.is_empty() {
            projects.extend(file_in(cwd));
        }
        let mut own = options.as_object().cloned().unwrap_or_default();
        // It names one file, and the resolvers below each have their own
        own.remove("tsconfig");
        let own = Value::Object(own);
        let resolvers = if projects.is_empty() {
            vec![(String::new(), Resolver::new(resolver_options(&own, defaults(None))))]
        } else {
            projects
                .into_iter()
                .map(|project| {
                    let options = resolver_options(&own, defaults(Some(&project)));
                    (project, Resolver::new(options))
                })
                .collect()
        };
        let always_try_types = options.get("alwaysTryTypes") != Some(&Value::Bool(false));
        Self { resolvers, always_try_types }
    }

    fn resolve(&self, specifier: &str, file: &str) -> Resolved {
        if is_nodejs_builtin_module(specifier) {
            return Resolved::Core;
        }
        let specifier = specifier.rfind('?').map_or(specifier, |query| &specifier[..query]);
        // The project closest to the file goes first
        let mut resolvers: Vec<_> = self.resolvers.iter().collect();
        let folder = node_path::dirname(file);
        resolvers.sort_by_key(|(project, _)| {
            node_path::relative(node_path::dirname(project), folder).split('/').count()
        });
        resolvers
            .into_iter()
            .map(|(_, resolver)| self.resolve_in(resolver, specifier, file))
            .find(Resolved::is_found)
            .unwrap_or(Resolved::NotFound)
    }

    fn resolve_in(&self, resolver: &Resolver, specifier: &str, file: &str) -> Resolved {
        let resolved = resolve_with(resolver, specifier, file);
        let is_javascript = resolved.path().is_some_and(|path| {
            matches!(node_path::extname(path), ".js" | ".jsx" | ".cjs" | ".mjs")
        });
        let is_missing = self.always_try_types && !resolved.is_found();
        if (is_javascript || is_missing)
            && !specifier.starts_with("@types/")
            && !specifier.starts_with(['.', '/'])
        {
            let package = match specifier.strip_prefix('@').and_then(|name| name.split_once('/')) {
                Some((scope, name)) => format!("@types/{scope}__{name}"),
                None => format!("@types/{specifier}"),
            };
            let types = resolve_with(resolver, &package, file);
            if types.is_found() {
                return types;
            }
        }
        resolved
    }
}

/// Finds the folders and files that a `project` pattern such as `packages/*/tsconfig.json` names.
fn expand_glob(cwd: &str, pattern: &str) -> Vec<String> {
    let full = node_path::resolve(cwd, pattern);
    if !pattern.contains(['*', '?', '{', '[', '!']) {
        return vec![full];
    }
    let fixed = full.split(['*', '?', '{', '[', '!']).next().unwrap_or("/");
    let root = &fixed[..=fixed.rfind('/').unwrap_or(0)];
    let mut found: Vec<String> = ignore::WalkBuilder::new(root)
        .standard_filters(false)
        .filter_entry(|entry| entry.file_name() != "node_modules")
        .build()
        .flatten()
        .map(|entry| entry.path().to_string_lossy().into_owned())
        .filter(|path| fast_glob::glob_match(&full, path))
        .collect();
    found.sort_unstable();
    found
}
