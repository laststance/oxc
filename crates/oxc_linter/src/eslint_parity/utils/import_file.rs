//! What the import rules know about the linted file and the files around it.

use std::{
    cell::{Cell, OnceCell, RefCell},
    fs,
    io::ErrorKind,
    path::Path,
    sync::{Arc, LazyLock},
    time::{Duration, Instant, SystemTime},
};

use cow_utils::CowUtils;
use papaya::HashMap;
use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};
use serde_json::Value;

use oxc_diagnostics::OxcDiagnostic;
use oxc_span::Span;

use crate::context::LintContext;

use super::{
    import::Original, import_export_map::ExportMap, import_module_info::ModuleInfo,
    import_requests::Request, import_resolve::Resolved, import_settings::ImportSettings, node_path,
};

/// Facts about a file that all import rules share. `FileCache` keeps one per file.
#[derive(Default)]
pub struct ImportFile<'a> {
    requests: OnceCell<Vec<Request<'a>>>,
    import: OnceCell<PerOriginal>,
    import_x: OnceCell<PerOriginal>,
}

struct PerOriginal {
    settings: Arc<ImportSettings>,
    /// Absolute path of the linted file.
    path: String,
    /// Folder of the closest `package.json`.
    package_path: OnceCell<Option<String>>,
    /// The same folder without symbolic links.
    real_package_path: OnceCell<String>,
    /// What each specifier in the linted file leads to.
    resolved: RefCell<FxHashMap<String, Result<Resolved, String>>>,
    /// Modules that rules have looked at for this file, so that each is checked on disk once.
    export_maps: Modules<ExportMap>,
    module_infos: Modules<ModuleInfo>,
}

/// Modules by path, with `None` for files that are none.
type Modules<T> = RefCell<FxHashMap<String, Option<Arc<T>>>>;

/// One rule at work on one file. A rule creates it at the start of `run_once`.
pub struct ImportContext<'c, 'a> {
    pub ctx: &'c LintContext<'a>,
    pub original: Original,
    pub settings: &'c ImportSettings,
    file: &'c ImportFile<'a>,
    shared: &'c PerOriginal,
    has_reported_resolver: Cell<bool>,
    /// Whether `find_from_linted_file` may look.
    asks_linted_file: bool,
}

impl<'c, 'a> ImportContext<'c, 'a> {
    pub fn new(ctx: &'c LintContext<'a>, original: Original) -> Self {
        let file = ctx.import_file();
        let cell = match original {
            Original::Import => &file.import,
            Original::ImportX => &file.import_x,
        };
        let shared = cell.get_or_init(|| {
            FOUND.take();
            let settings = ImportSettings::of(ctx, original);
            let path = node_path::resolve(&settings.cwd, &ctx.file_path().to_string_lossy());
            PerOriginal {
                settings,
                path,
                package_path: OnceCell::new(),
                real_package_path: OnceCell::new(),
                resolved: RefCell::default(),
                export_maps: RefCell::default(),
                module_infos: RefCell::default(),
            }
        });
        Self {
            ctx,
            original,
            settings: &shared.settings,
            file,
            shared,
            has_reported_resolver: Cell::new(false),
            asks_linted_file: true,
        }
    }

    /// The same for facts about the whole project, which must not depend on the linted file.
    pub fn for_project(&self) -> Self {
        Self { has_reported_resolver: Cell::new(false), asks_linted_file: false, ..*self }
    }

    /// Looks for a package from the linted file, after the file that names it did not find it.
    ///
    /// The answer is different for each linted file. Oxlint lints several files at once, so nothing
    /// that they share may keep it.
    pub fn find_from_linted_file(&self, specifier: &str) -> Option<Arc<str>> {
        if !self.asks_linted_file || !self.settings.resolvers.asks_linted_file(specifier) {
            return None;
        }
        self.settings.resolve(specifier, self.path()).ok()?.path().map(Arc::from)
    }

    /// Absolute path of the linted file, which ESLint calls `physicalFilename`.
    pub fn path(&self) -> &'c str {
        &self.shared.path
    }

    pub fn export_maps(&self) -> &'c Modules<ExportMap> {
        &self.shared.export_maps
    }

    pub fn module_infos(&self) -> &'c Modules<ModuleInfo> {
        &self.shared.module_infos
    }

    /// Every place in the file that names another module, in source order.
    pub fn requests(&self) -> &'c [Request<'a>] {
        self.file.requests.get_or_init(|| super::import_requests::find(self.ctx))
    }

    /// Resolves a specifier from the linted file.
    ///
    /// A resolver that does not exist is reported once per rule and file, on the first character.
    pub fn resolve(&self, specifier: &str) -> Resolved {
        if let Some(known) = self.shared.resolved.borrow().get(specifier) {
            return self.report_resolver_error(known.clone());
        }
        let resolved = self.settings.resolve(specifier, self.path());
        self.shared.resolved.borrow_mut().insert(specifier.to_string(), resolved.clone());
        self.report_resolver_error(resolved)
    }

    fn report_resolver_error(&self, resolved: Result<Resolved, String>) -> Resolved {
        resolved.unwrap_or_else(|error| {
            if !self.has_reported_resolver.replace(true) {
                self.ctx.diagnostic(
                    OxcDiagnostic::warn(format!("Resolve error: {error}"))
                        .with_label(Span::empty(0)),
                );
            }
            Resolved::NotFound
        })
    }

    /// Folder of the closest `package.json`, or the folder that ESLint runs in.
    pub fn package_path(&self) -> &'c str {
        let found = self.shared.package_path.get_or_init(|| {
            let manifest = self.settings.find_package_json(self.path())?;
            Some(node_path::dirname(&manifest).to_string())
        });
        found.as_deref().unwrap_or(&self.shared.settings.cwd)
    }

    /// The package folder to compare a resolved path with.
    ///
    /// `eslint-plugin-import-x` follows symbolic links if the path is outside of the package.
    pub fn package_path_for(&self, path: &str) -> &'c str {
        let package = self.package_path();
        if self.original == Original::Import || !is_outside(package, path) {
            return package;
        }
        let real = self.shared.real_package_path.get_or_init(|| {
            let manifest = node_path::join(package, "package.json");
            let real = if self.settings.has_manifest(&manifest) {
                real_path(&manifest).map(|manifest| node_path::dirname(&manifest).to_string())
            } else {
                real_path(package)
            };
            real.unwrap_or_else(|| package.to_string())
        });
        if is_outside(real, path) { package } else { real }
    }
}

impl ImportContext<'_, '_> {
    /// Whether Node.js runs a file as CommonJS, unless it holds an `import` statement.
    pub fn may_be_common_js(&self, path: &str) -> bool {
        match node_path::extname(path) {
            ".cjs" | ".cts" => return true,
            ".mjs" | ".mts" => return false,
            _ => {}
        }
        let package = self.settings.read_package_up(path);
        let kind =
            package.as_ref().and_then(|(package, _)| package.as_ref().as_ref().ok()?.get("type"));
        kind.and_then(Value::as_str) != Some("module")
    }
}

/// Whether `path.relative(folder, path)` starts with `..`.
pub fn is_outside(folder: &str, path: &str) -> bool {
    node_path::relative(folder, path).starts_with("..")
}

pub fn real_path(path: &str) -> Option<String> {
    fs::canonicalize(path).ok().map(|real| real.to_string_lossy().into_owned())
}

/// A `package.json`, or the reason why it is not one.
pub type Package = Result<Value, String>;

type Packages = HashMap<String, (Option<SystemTime>, Arc<Package>), FxBuildHasher>;

/// What the rules of this thread have found on disk since they started on the linted file.
///
/// Several rules ask for the `package.json` of the file and of each import, and every question was a
/// few system calls. `ImportContext::new` empties it, so no answer outlives the lint of one file.
#[derive(Default)]
struct Found {
    /// The closest `package.json` above each folder.
    manifests: FxHashMap<String, Option<String>>,
    /// Each `package.json` by its path.
    packages: FxHashMap<String, Option<Arc<Package>>>,
    /// Whether a path is a folder.
    folders: FxHashMap<String, bool>,
    /// What is in each folder.
    listings: FxHashMap<String, Arc<Listing>>,
}

thread_local! {
    static FOUND: RefCell<Found> = RefCell::default();
}

/// Whether the next change on disk gets another time than this one.
///
/// Linux takes the time of a change from a clock with a tick of a few milliseconds, so two changes can
/// share one. An editor would then keep what was there between them until the next change.
fn is_settled(modified: SystemTime) -> bool {
    modified.elapsed().is_ok_and(|age| age > Duration::from_secs(1))
}

/// Files by path. An entry holds as long as the file does not change.
static PACKAGES: LazyLock<Packages> = LazyLock::new(Packages::default);

/// Whether a path is a folder.
///
/// The search for a package asks for `node_modules` in every folder on the way up, for each import of
/// the file again.
pub fn is_folder(path: &str) -> bool {
    if let Some(known) = FOUND.with_borrow(|found| found.folders.get(path).copied()) {
        return known;
    }
    let is_folder = Path::new(path).is_dir();
    FOUND.with_borrow_mut(|found| found.folders.insert(path.to_string(), is_folder));
    is_folder
}

/// Whether there can be something at this path. An answer of `false` is certain.
///
/// An import without an extension means one of about ten files, and most of them do not exist. The
/// entries of the folder rule them out together.
pub fn may_exist(path: &str) -> bool {
    let name = node_path::basename(path);
    // The file system may write such a name in another way
    if !name.is_ascii() || path.ends_with('/') {
        return true;
    }
    let folder = node_path::dirname(path);
    let known = FOUND.with_borrow(|found| found.listings.get(folder).cloned());
    let listing = known.unwrap_or_else(|| {
        let listing = list_folder(folder);
        FOUND.with_borrow_mut(|found| {
            found.listings.insert(folder.to_string(), Arc::clone(&listing));
        });
        listing
    });
    let lowercase = listing.lowercase.as_ref();
    lowercase.is_none_or(|names| names.contains(name.cow_to_ascii_lowercase().as_ref()))
}

/// Reads a `package.json`.
///
/// @returns `None` if there is no such file, and an error if it holds no JSON.
pub fn read_json(path: &str) -> Option<Arc<Package>> {
    if let Some(known) = FOUND.with_borrow(|found| found.packages.get(path).cloned()) {
        return known;
    }
    let package = read_changed_json(path);
    FOUND.with_borrow_mut(|found| found.packages.insert(path.to_string(), package.clone()));
    package
}

/// `read_json` for a file that this thread has not asked about yet.
fn read_changed_json(path: &str) -> Option<Arc<Package>> {
    let modified = fs::metadata(path).ok()?.modified().ok();
    let packages = PACKAGES.pin();
    if let Some((known, package)) = packages.get(path)
        && *known == modified
    {
        return Some(Arc::clone(package));
    }
    let text = fs::read_to_string(path).ok()?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let package = Arc::new(serde_json::from_str(text).map_err(|_| text.to_string()));
    if modified.is_some_and(is_settled) {
        packages.insert(path.to_string(), (modified, Arc::clone(&package)));
    }
    Some(package)
}

impl ImportSettings {
    /// Resolves a specifier from any file. Rules call it for what an imported file imports.
    ///
    /// # Errors
    /// Returns the text of the error for a resolver that does not exist.
    pub fn resolve(&self, specifier: &str, file: &str) -> Result<Resolved, String> {
        if self.core_modules.iter().any(|name| name == specifier) {
            return Ok(Resolved::Core);
        }
        let key = (node_path::dirname(file).to_string(), specifier.to_string());
        let resolved = self.resolved.pin();
        if let Some((since, known)) = resolved.get(&key)
            && since.elapsed() < self.cache_lifetime
        {
            return Ok(known.clone());
        }
        let base_folder = || {
            let manifest = self.find_package_json(file);
            manifest.map_or_else(|| self.cwd.clone(), |it| node_path::dirname(&it).to_string())
        };
        let found = self.resolvers.resolve(specifier, file, &base_folder)?;
        // A missing file can appear at any time, and the originals notice it at once
        if found.is_found() {
            resolved.insert(key, (Instant::now(), found.clone()));
        }
        Ok(found)
    }

    /// Whether there is a `package.json` at this path. One recorded test hides all of them.
    fn has_manifest(&self, path: &str) -> bool {
        !self.hides_package_json && fs::exists(path).unwrap_or(false)
    }

    /// Finds the closest `package.json` above a file or folder.
    pub fn find_package_json(&self, start: &str) -> Option<String> {
        if self.hides_package_json {
            return None;
        }
        // Each folder on the way up gets the same answer
        let mut passed = vec![];
        let mut folder = start;
        let manifest = loop {
            if let Some(known) = FOUND.with_borrow(|found| found.manifests.get(folder).cloned()) {
                break known;
            }
            passed.push(folder);
            let path = node_path::join(folder, "package.json");
            if self.has_manifest(&path) {
                break Some(path);
            }
            if folder == "/" {
                break None;
            }
            folder = node_path::dirname(folder);
        };
        FOUND.with_borrow_mut(|found| {
            for folder in passed {
                found.manifests.insert(folder.to_string(), manifest.clone());
            }
        });
        manifest
    }

    /// Reads the closest `package.json` above a file, and gives its path as well.
    ///
    /// @returns `None` if there is none, or if it holds no JSON.
    pub fn read_package_up(&self, start: &str) -> Option<(Arc<Package>, String)> {
        let path = self.find_package_json(start)?;
        let package = read_json(&path)?;
        package.is_ok().then_some((package, path))
    }

    /// Finds the closest `package.json` with a name, and gives that name and its path.
    pub fn named_package_of(&self, file: &str) -> Option<(String, String)> {
        let mut start = file.to_string();
        loop {
            let (package, path) = self.read_package_up(&start)?;
            let name = package.as_ref().as_ref().ok()?.get("name").and_then(Value::as_str);
            if let Some(name) = name.filter(|name| !name.is_empty()) {
                return Some((name.to_string(), path));
            }
            let folder = node_path::dirname(&path);
            if folder == "/" {
                return None;
            }
            start = node_path::dirname(folder).to_string();
        }
    }
}

type Listings = HashMap<String, (SystemTime, Arc<Listing>), FxBuildHasher>;

/// The entries of folders. A listing holds as long as the folder does not change.
static LISTINGS: LazyLock<Listings> = LazyLock::new(Listings::default);

/// The names of the entries of a folder.
struct Listing {
    names: Vec<String>,
    /// The names in lower case, because most computers take `A.js` and `a.js` for one file.
    ///
    /// Nothing, if the folder cannot be read, or if a name has a letter that the file system may write
    /// in another way.
    lowercase: Option<FxHashSet<String>>,
}

/// `fs.readdirSync`, with no names for what is no folder.
///
/// `check_casing` asks for the folder of every file that an import leads to, and `may_exist` for the
/// folder that it names.
fn list_folder(folder: &str) -> Arc<Listing> {
    // A file that appears or goes changes the time of its folder
    let modified = fs::metadata(folder).and_then(|metadata| metadata.modified()).ok();
    let listings = LISTINGS.pin();
    if let Some((known, listing)) = listings.get(folder)
        && Some(*known) == modified
    {
        return Arc::clone(listing);
    }
    let entries = fs::read_dir(folder);
    let is_known = match &entries {
        Ok(_) => true,
        Err(error) => matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory),
    };
    let names: Vec<String> = entries
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    let lowercase = (is_known && names.iter().all(|name| name.is_ascii()))
        .then(|| names.iter().map(|name| name.cow_to_ascii_lowercase().into_owned()).collect());
    let listing = Arc::new(Listing { names, lowercase });
    if let Some(modified) = modified
        && is_settled(modified)
    {
        listings.insert(folder.to_string(), (modified, Arc::clone(&listing)));
    }
    listing
}

impl ImportSettings {
    /// Whether each part of the path is written as on disk, which the originals call
    /// `fileExistsWithCaseSync`.
    ///
    /// @param `is_strict` - Also check the folder that ESLint runs in and those above it.
    pub fn has_right_casing(&self, path: &str, is_strict: bool, original: Original) -> bool {
        *node_path::HAS_CASE_SENSITIVE_FILES || self.check_casing(path, is_strict, original, true)
    }

    /// The same, on every file system.
    ///
    /// @param `is_file` - Whether the path names the file and not a folder around it.
    pub fn check_casing(
        &self,
        path: &str,
        is_strict: bool,
        original: Original,
        is_file: bool,
    ) -> bool {
        if path == "/" || (!is_strict && path.eq_ignore_ascii_case(&self.cwd)) {
            return true;
        }
        // The original does not check the first folder of a relative path
        if self.shown_path(path) != path && !self.shown_path(path).contains('/') {
            return true;
        }
        let key = (path.to_string(), is_strict);
        let known = self.casing.pin();
        if let Some((since, result)) = known.get(&key)
            && since.elapsed() < self.cache_lifetime
        {
            return *result;
        }
        let (folder, name) = (node_path::dirname(path), node_path::basename(path));
        let listing = list_folder(folder);
        let names = &listing.names;
        let result = if names.iter().any(|other| other == name) {
            self.check_casing(folder, is_strict, original, false)
        } else if original == Original::Import
            || names.iter().any(|other| other.eq_ignore_ascii_case(name))
        {
            false
        } else if is_file {
            // A bundler reads what follows `?` or `#`
            path.rfind(['?', '#'])
                .is_some_and(|end| self.check_casing(&path[..end], is_strict, original, true))
        } else {
            // A folder that is not there at all belongs to a virtual file system
            true
        };
        known.insert(key, (Instant::now(), result));
        result
    }
}

#[test]
fn test() {
    crate::eslint_parity::port_cases::test("import_file");
}
