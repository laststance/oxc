//! Which exports of a project other files use, for `no-unused-modules`.
//!
//! The originals read all files once, when they lint the first one. So does this, and it keeps the
//! answer for the whole run.

use std::{
    fs,
    sync::{Arc, OnceLock},
};

use papaya::HashMap;
use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};

use super::{
    import::Original,
    import_file::ImportContext,
    import_module::Edge,
    is_glob::is_glob,
    minimatch::{GlobOptions, Minimatch, brace_expand},
    node_path::{self, extname, join, resolve},
};

/// What a file exports or takes from another one.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Key {
    Default,
    /// `import * as a`
    Namespace,
    /// `export * from`
    Star,
    Name(String),
}

impl Key {
    pub fn new(name: &str) -> Self {
        if name == "default" { Self::Default } else { Self::Name(name.to_string()) }
    }
}

/// The exports of all files that the options name.
#[derive(Debug, Default)]
pub struct Usage {
    pub files: FxHashSet<String>,
    /// Files whose exports nobody has to use.
    pub ignored: FxHashSet<String>,
    /// Exports by file, and whether another file uses them.
    exports: FxHashMap<String, FxHashMap<Key, bool>>,
    /// What each file takes from which other one.
    imports: FxHashMap<String, FxHashSet<(String, Key)>>,
}

/// One entry per set of options.
pub type UsageCache = HashMap<String, Arc<OnceLock<Usage>>, FxBuildHasher>;

impl ImportContext<'_, '_> {
    /// Reads all files that `src` names, or gives what an earlier call found out.
    ///
    /// @param `src` - Files, folders or glob patterns. Without any, this is the working folder.
    /// @param `ignored` - The same, for files whose exports nobody has to use.
    pub fn usage(&self, src: Option<&[String]>, ignored: &[String]) -> Arc<OnceLock<Usage>> {
        let is_typescript = self.ctx.source_type().is_typescript();
        let key = serde_json::json!([src, ignored, is_typescript]).to_string();
        let cache = self.settings.usages.pin();
        let usage = Arc::clone(cache.get_or_insert_with(key, Arc::default));
        usage.get_or_init(|| {
            let folder = [self.settings.cwd.clone()];
            let mut files = self.list_files(src.unwrap_or(&folder));
            files.retain(|file| !is_in_node_modules(file));
            Usage::read(files, self.list_files(ignored), &self.for_project())
        });
        usage
    }

    fn list_files(&self, patterns: &[String]) -> FxHashSet<String> {
        let mut found = FxHashSet::default();
        let list = Listing { imports: self, dot: false };
        for pattern in patterns.iter().filter(|pattern| !pattern.is_empty()) {
            match self.original {
                Original::Import => {
                    // A pattern with a hidden name also finds other hidden files
                    let dot = pattern.split('/').any(|part| {
                        part.starts_with('.') && part.len() > 1 && !part.starts_with("..")
                    });
                    Listing { dot, ..list }.find(pattern, &mut found);
                }
                Original::ImportX => {
                    if list.add_path(&resolve(&self.settings.cwd, pattern), &mut found)
                        || !is_glob(pattern)
                    {
                        continue;
                    }
                    for pattern in brace_expand(pattern) {
                        list.find(&pattern, &mut found);
                    }
                }
            }
        }
        found
    }
}

pub fn is_in_node_modules(path: &str) -> bool {
    path.contains("/node_modules/")
}

/// Lists files the way each original does it.
#[derive(Clone, Copy)]
struct Listing<'l, 'c, 'a> {
    imports: &'l ImportContext<'c, 'a>,
    /// Whether hidden files count.
    dot: bool,
}

impl Listing<'_, '_, '_> {
    /// Adds a file, all files of a folder, or those that a glob pattern matches.
    fn find(&self, pattern: &str, found: &mut FxHashSet<String>) {
        let pattern_path = resolve(&self.imports.settings.cwd, pattern);
        if self.add_path(&pattern_path, found) || !is_glob(pattern) {
            return;
        }
        // The names in front of the first sign with a meaning are plain folders
        let segments: Vec<&str> = pattern_path.split('/').collect();
        let last = segments.len() - 1;
        let is_plain =
            |segment: &&&str| !segment.contains(['*', '?', '[', ']', '{', '}', '(', '!']);
        let plain = segments[..last].iter().take_while(is_plain).count();
        let folder = segments[..plain].join("/");
        let rest = &segments[plain..];
        let is_deep = rest.len() > 1 || rest.iter().any(|segment| segment.contains("**"));
        let options = GlobOptions { dot: true, match_base: true, ..GlobOptions::default() };
        let glob = self.imports.original.glob(&pattern_path, options);
        self.walk(if folder.is_empty() { "/" } else { &folder }, is_deep, Some(&glob), found);
    }

    /// Adds a path that exists.
    fn add_path(&self, path: &str, found: &mut FxHashSet<String>) -> bool {
        let Ok(metadata) = fs::metadata(path) else { return false };
        if metadata.is_dir() {
            self.walk(path, true, None, found);
        } else if self.imports.original == Original::Import || self.has_extension(path) {
            found.insert(path.to_string());
        }
        true
    }

    fn has_extension(&self, path: &str) -> bool {
        let extensions = &self.imports.settings.extensions;
        let extension = extname(path);
        extensions.iter().any(|other| {
            other.strip_prefix('.').unwrap_or(other) == extension.trim_start_matches('.')
                && !extension.is_empty()
        })
    }

    fn walk(
        &self,
        folder: &str,
        is_deep: bool,
        glob: Option<&Minimatch>,
        found: &mut FxHashSet<String>,
    ) {
        let Ok(entries) = fs::read_dir(folder) else { return };
        for entry in entries.flatten() {
            let path = join(folder, &entry.file_name().to_string_lossy());
            // This follows a symbolic link
            let Ok(metadata) = fs::metadata(&path) else { continue };
            if self.is_skipped(&path, metadata.is_dir()) {
                continue;
            }
            if metadata.is_dir() {
                if is_deep {
                    self.walk(&path, is_deep, glob, found);
                }
                continue;
            }
            // One original takes files with any extension if the pattern matches them
            let has_extension = (glob.is_some() && self.imports.original == Original::Import)
                || self.has_extension(&path);
            if has_extension && glob.is_none_or(|glob| glob.matches(&path)) {
                found.insert(path);
            }
        }
    }

    /// Whether ESLint ignores a path that no config mentions.
    fn is_skipped(&self, path: &str, is_folder: bool) -> bool {
        let is_hidden =
            |name: &str| name.starts_with('.') && name != ".." && !name.starts_with(".eslintrc.");
        if self.imports.original == Original::ImportX {
            let name = node_path::basename(path);
            return name.starts_with('.') || name == "node_modules";
        }
        let relative = node_path::relative(&self.imports.settings.cwd, path);
        let names: Vec<&str> = relative.split('/').collect();
        let folders = if is_folder { names.as_slice() } else { &names[..names.len() - 1] };
        folders.contains(&"node_modules") || (!self.dot && names.into_iter().any(is_hidden))
    }
}

impl Usage {
    fn read(files: FxHashSet<String>, ignored: FxHashSet<String>, imports: &ImportContext) -> Self {
        let mut usage = Self { files, ignored, ..Self::default() };
        let mut stars: Vec<String> = vec![];
        for file in &usage.files {
            let facts = Facts::read(file, imports);
            if facts.is_module {
                stars.extend(facts.stars);
                usage.imports.insert(file.clone(), facts.imports);
                if usage.ignored.contains(file) {
                    continue;
                }
            }
            let keys = facts.exports.into_iter().chain([Key::Star, Key::Namespace]);
            usage.exports.insert(file.clone(), keys.map(|key| (key, false)).collect());
        }
        let stars = stars.into_iter().map(|path| (path, Key::Star));
        for (path, key) in stars.chain(usage.imports.values().flatten().cloned()) {
            if let Some(is_used) = usage.exports.get_mut(&path).and_then(|it| it.get_mut(&key)) {
                *is_used = true;
            }
        }
        usage
    }

    /// Whether any file uses an export. An export that is not on disk yet has no use.
    pub fn is_used(&self, file: &str, key: &Key) -> bool {
        self.exports.get(file).and_then(|exports| exports.get(key)).copied().unwrap_or_default()
    }

    /// Whether a file takes something from another one.
    pub fn takes(&self, file: &str, matches: impl Fn(&str, &Key) -> bool) -> bool {
        self.imports
            .get(file)
            .is_some_and(|imports| imports.iter().any(|(path, key)| matches(path, key)))
    }
}

/// What one file exports and imports.
#[derive(Default)]
struct Facts {
    /// Whether the original could read it.
    is_module: bool,
    exports: Vec<Key>,
    imports: FxHashSet<(String, Key)>,
    /// Paths of the files behind `export * from`.
    stars: Vec<String>,
}

impl Facts {
    fn read(file: &str, imports: &ImportContext) -> Self {
        let mut facts = Self::default();
        match imports.original {
            Original::Import => {
                let Some(map) = imports.export_map_at(file) else { return facts };
                facts.stars = map.star_paths(imports);
                for (name, reexport) in &map.reexports {
                    facts.exports.push(Key::new(name));
                    if let Some(target) = imports.export_map_of(&reexport.target, file) {
                        facts.imports.insert((target.path.clone(), Key::new(&reexport.local)));
                    }
                }
                facts.exports.extend(map.own.keys().map(|name| Key::new(name)));
                // The original does not see that `{ default as a }` is the default export
                facts.add_edges(map.edges_by_path(imports), |name| Key::Name(name.to_string()));
            }
            Original::ImportX => {
                let Some(info) = imports.module_info_at(file) else { return facts };
                facts.stars = info.star_paths(imports);
                for (name, reexport) in &info.reexports {
                    facts.exports.push(Key::new(name));
                    if let Some(target) = imports.module_info_of(&reexport.target, file) {
                        facts.imports.insert((target.path.clone(), Key::new(&reexport.local)));
                    }
                }
                for (name, own) in &info.own {
                    facts.exports.push(Key::new(name));
                    let namespace = own.namespace.as_ref();
                    if let Some(info) = namespace.and_then(|it| imports.module_info_of(it, file)) {
                        facts.imports.insert((info.path.clone(), Key::Namespace));
                    }
                }
                facts.add_edges(info.edges_by_path(imports), Key::new);
            }
        }
        facts.is_module = true;
        facts
    }

    fn add_edges(&mut self, groups: Vec<(Arc<str>, Vec<&Edge>)>, key_of: impl Fn(&str) -> Key) {
        for (path, edges) in groups.into_iter().filter(|(path, _)| !is_in_node_modules(path)) {
            for edge in edges {
                let mut add = |key: Key| self.imports.insert((path.to_string(), key));
                for name in &edge.names {
                    add(key_of(name));
                }
                if edge.has_default {
                    add(Key::Default);
                }
                if edge.has_namespace {
                    add(Key::Namespace);
                }
            }
        }
    }
}
