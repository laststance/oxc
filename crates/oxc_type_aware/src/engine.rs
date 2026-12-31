//! Builds TypeScript programs for the files of one lint run and visits each file with its checker.
//!
//! Adapted from `crates/tsrs_lint/src/engine.rs` of tsrs 7.1.0, licensed under Apache-2.0. Changes:
//! it calls a visitor instead of running its own rules and writing protocol frames, a thread takes all files
//! of a checker and not single ones, and it leaves out content mappers, timings, type-check diagnostics and
//! freeing of leaf files.
//!
//! `find_projects` picks the `tsconfig.json` of a file as the project service of TypeScript does, because
//! typescript-eslint uses that. How programs share work is the same as in `tsrs-lint`.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

use rustc_hash::{FxHashMap, FxHashSet};

use tsrs_ast::{Diagnostic as TsDiagnostic, SourceFile, SourceFileParseOptions};
use tsrs_compiler::{CompilerHost, Context, Program, ProgramOptions};
use tsrs_contentmapper as contentmapper;
use tsrs_core::tspath;
use tsrs_core::{
    CompilerOptions, JsxEmit, ModuleKind, ModuleResolutionKind, P, ScriptTarget, Tristate,
};
use tsrs_module::Resolver;
use tsrs_tsoptions::{
    ExtendedConfigCache, ExtendedConfigCacheEntry, ParseConfigHost, ParsedCommandLine,
};
use tsrs_vfs::{FS, bundled, cachedvfs, osvfs, wrapvfs};

use crate::{TypeServices, services::ProjectValues};

/// The files of one run.
#[derive(Default)]
pub struct Request {
    /// Absolute paths of the files to visit.
    pub files: Vec<String>,
    /// Files that are read from memory, by absolute path. An editor passes unsaved text here.
    pub source_overrides: FxHashMap<String, String>,
    /// Absolute path of the folder that the run started in.
    pub cwd: String,
    /// Folder of the `lib.*.d.ts` files, in place of the ones in the binary.
    pub default_lib: Option<String>,
    /// How many threads ask for types at the same time, or the number of cores. The answers do not depend on it.
    /// The files of a program load on more threads for a short time, unless this is 1.
    pub threads: Option<usize>,
}

/// An error in a `tsconfig.json`. Its files are only left out if nobody can read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    /// Absolute path of the config file.
    pub path: String,
    pub message: String,
    /// Start and end in bytes, if the error has a place in the file.
    pub range: Option<(u32, u32)>,
}

/// Asks for the types of files. [`run`] calls it from several threads. An index is one in [`Request::files`].
pub trait Visitor: Sync {
    /// Whether something about one of these files depends on the whole project. If not, only `visit_file` follows.
    fn needs_project(&self, indexes: &[usize]) -> bool;

    /// Works out what depends on the whole project, with `TypeServices::project_value`. It gets the types of any
    /// file. One checker does this before its own files, the same one in every run, while the others go on.
    fn visit_project(&self, types: &TypeServices);

    fn visit_file(&self, types: &TypeServices, index: usize);

    /// Comes after all other visits of the project, once for each file.
    fn visit_file_with_project(&self, types: &TypeServices, index: usize);
}

#[derive(Default)]
struct RequestRegions {
    loaders: Arc<tsrs_compiler::ProgramRegions>,
}

/// What the programs of one request share, as the projects of a `tsc -b` do. Each value is made once, in a registered
/// region of its own kept until the request ends, so what it fills lazily goes there too (`arena::enter_owner`).
#[derive(Default)]
struct Shared {
    /// [`Request::default_lib`].
    default_lib: Option<String>,
    /// Number of programs that have not ended.
    running: AtomicUsize,
    // By the name asked for, which is absolute: a command line keeps the spelling it was parsed from.
    references: tsrs_core::collections::SyncMap<String, Option<P<ParsedCommandLine>>>,
    files: tsrs_core::collections::SyncMap<SourceFileParseOptions, Option<P<SourceFile>>>,
    files_in_flight: Mutex<FxHashMap<SourceFileParseOptions, Arc<Mutex<()>>>>,
    extended_configs: tsrs_core::collections::SyncMap<tspath::Path, P<ExtendedConfigCacheEntry>>,
    package_json_cache: OnceLock<P<tsrs_module::packagejson::InfoCache>>,
    // Module resolutions, one cache per set of resolution inputs (`Shared::module_resolution_cache`).
    module_resolutions:
        tsrs_core::collections::SyncMap<String, Arc<tsrs_module::SharedModuleResolutionCache>>,
    type_directives: Mutex<FxHashMap<String, TypeDirectives>>,
    regions: Mutex<Vec<tsrs_core::arena::Region>>,
}

impl Shared {
    fn keep<T>(&self, first_chunk: usize, make: impl FnOnce() -> T) -> T {
        // Large slabs keep request-scoped data out of the standard slabs short-lived program regions share.
        let region = tsrs_core::arena::Region::new_in_large_slabs(first_chunk);
        let _scope = region.enter();
        let value = make();
        region.trim();
        self.regions.lock().unwrap().push(region);
        value
    }

    fn keep_option<T>(&self, first_chunk: usize, make: impl FnOnce() -> Option<T>) -> Option<T> {
        let region = tsrs_core::arena::Region::new_in_large_slabs(first_chunk);
        let value = {
            let _scope = region.enter();
            make()
        }?;
        region.trim();
        self.regions.lock().unwrap().push(region);
        Some(value)
    }

    fn package_json_cache(&self, cwd: &str, fs: &dyn FS) -> P<tsrs_module::packagejson::InfoCache> {
        *self.package_json_cache.get_or_init(|| {
            self.keep(0, || {
                P::new(tsrs_module::packagejson::new_info_cache(
                    cwd,
                    fs.use_case_sensitive_file_names(),
                ))
            })
        })
    }
}

impl Shared {
    /// The module resolutions of the programs whose resolution inputs match these: the same
    /// `tsrs_module::module_resolution_inputs_key` and the same project references, whose redirects change what a
    /// resolution finds. Their entries live in the cache's own region, so they outlive the program that resolved
    /// them.
    fn module_resolution_cache(
        &self,
        options: &tsrs_module::ResolverOptions<'_>,
        references: &str,
    ) -> Arc<tsrs_module::SharedModuleResolutionCache> {
        let key = format!("{references}\n{}", tsrs_module::module_resolution_inputs_key(options));
        if let Some(cache) = self.module_resolutions.load(&key) {
            return cache;
        }
        self.module_resolutions.load_or_store(key, Arc::default()).0
    }
}

impl ExtendedConfigCache for Shared {
    fn get_extended_config(
        &self,
        file_name: &str,
        path: &tspath::Path,
        resolution_stack: &[tspath::Path],
        host: &dyn ParseConfigHost,
    ) -> P<ExtendedConfigCacheEntry> {
        if let Some(entry) = self.extended_configs.load(path) {
            return entry;
        }
        let entry = self.keep(0, || {
            tsrs_tsoptions::parse_extended_config(
                file_name,
                path.clone(),
                resolution_stack,
                host,
                Some(self),
            )
        });
        self.extended_configs.load_or_store(path.clone(), entry).0
    }
}

#[expect(clippy::struct_field_names, reason = "the file it comes from has this name")]
struct Host {
    host: Arc<dyn CompilerHost>,
    shared: Arc<Shared>,
    config: P<ParsedCommandLine>,
}

impl CompilerHost for Host {
    fn fs(&self) -> &dyn FS {
        self.host.fs()
    }
    fn default_library_path(&self) -> &str {
        self.host.default_library_path()
    }
    fn get_current_directory(&self) -> &str {
        self.host.get_current_directory()
    }
    fn trace(&self, msg: &'static tsrs_diagnostics::Message, args: &[&dyn std::fmt::Display]) {
        self.host.trace(msg, args);
    }
    fn get_source_file(&self, opts: SourceFileParseOptions) -> Option<P<SourceFile>> {
        // A program's own source files go to its loader regions and are freed with it, so a request over many
        // disjoint projects never holds all of their trees at once. Only what a program reaches outside its roots
        // (declarations, other projects' sources) is kept for the request.
        if !tspath::is_declaration_file_name(&opts.file_name)
            && self.config.file_names_by_path().contains_key(&opts.path)
        {
            return self.host.get_source_file(opts);
        }
        if let Some(file) = self.shared.files.load(&opts) {
            return file;
        }
        // Singleflight per parse key so concurrent programs do not parse, bind, and retain duplicate regions.
        let slot = {
            let mut in_flight = self.shared.files_in_flight.lock().unwrap();
            if let Some(file) = self.shared.files.load(&opts) {
                return file;
            }
            Arc::clone(in_flight.entry(opts.clone()).or_default())
        };
        let _guard = slot.lock().unwrap();
        if let Some(file) = self.shared.files.load(&opts) {
            return file;
        }
        // Text, tree and binder data take about 8 times the text (fileregions.rs).
        let size = self
            .fs()
            .stat(&opts.file_name)
            .map_or(0, |info| usize::try_from(info.size()).unwrap_or(0));
        let file = self.shared.keep_option(
            size.saturating_mul(10).saturating_add(4 << 10).min(64 << 20),
            || {
                // Never as a root of the asking program: a root may get a file region (fileregions.rs), which that
                // program frees, and this file outlives it.
                // Bound here, in its region: a program that bound it later would bind it in a region of its own.
                tsrs_compiler::fileregions::parse_task(false, None, || {
                    self.host.get_source_file(opts.clone())
                })
                .inspect(|&f| tsrs_binder::bind_source_file(f))
            },
        );
        self.shared.files.store(opts.clone(), file);
        self.shared.files_in_flight.lock().unwrap().remove(&opts);
        file
    }
    fn get_content_mapped_source_files(
        &self,
        parse_options: SourceFileParseOptions,
        mapper: &contentmapper::Mapper,
    ) -> Result<contentmapper::SourceFiles, contentmapper::Error> {
        self.host.get_content_mapped_source_files(parse_options, mapper)
    }
    fn content_mapper_project(&self) -> Option<Arc<dyn contentmapper::Project>> {
        self.host.content_mapper_project()
    }
    fn get_resolved_project_reference(
        &self,
        file_name: &str,
        path: tspath::Path,
    ) -> Option<P<ParsedCommandLine>> {
        if let Some(config) = self.shared.references.load(file_name) {
            return config;
        }
        let config =
            self.shared.keep(0, || self.host.get_resolved_project_reference(file_name, path));
        self.shared.references.load_or_store(file_name.into(), config).0
    }
}

struct ConfigHost {
    fs: Arc<dyn FS>,
    cwd: String,
    shared: Arc<Shared>,
}

impl ParseConfigHost for ConfigHost {
    fn fs(&self) -> &dyn FS {
        &*self.fs
    }
    fn get_current_directory(&self) -> &str {
        &self.cwd
    }
}

struct ProgramOwner(&'static Program);

impl Drop for ProgramOwner {
    fn drop(&mut self) {
        // SAFETY: each program is created once here, is never shared with another version, and all
        // checker handles have been dropped.
        unsafe {
            tsrs_compiler::free_unshared_program(self.0);
        }
    }
}

/// Type-checks the projects of all files in `request` and calls `visitor` for each file.
///
/// The type-aware pass of the linter calls it once per run, so all rules share one analysis.
/// Several threads call `visitor` at once, each with a checker of its own. Checking recurses deeply,
/// so these threads have large stacks.
///
/// @param finish - Gets the errors in the `tsconfig.json` files after the last visit, or a text if a file
/// cannot be loaded. The memory of the programs is only freed after it, which takes a while. So a caller
/// that needs the answer soon starts this on another thread.
///
/// # Panics
/// Panics if a thread cannot start.
pub fn run(
    request: Request,
    visitor: &dyn Visitor,
    finish: impl FnOnce(Result<Vec<ConfigError>, String>) + Send,
) {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("type-aware".into())
            .stack_size(STACK_SIZE)
            .spawn_scoped(scope, || match run_on_large_stack(request, visitor) {
                Ok((errors, memory)) => {
                    finish(Ok(errors));
                    drop(memory);
                }
                Err(error) => finish(Err(error)),
            })
            .expect("failed to start the type-aware thread")
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
    });
}

/// Address space only. The system adds memory as a stack grows.
const STACK_SIZE: usize = if cfg!(target_pointer_width = "64") { 512 << 20 } else { 64 << 20 };

fn run_on_large_stack(
    request: Request,
    visitor: &dyn Visitor,
) -> Result<(Vec<ConfigError>, RunMemory), String> {
    // The presets that `tsrs-lint` runs with
    tsrs_core::fast::set_enabled(true);
    let Request { files, source_overrides, cwd, default_lib, threads } = request;
    let threads = Threads::new(threads.unwrap_or_else(cores));
    let overrides = Arc::new(source_overrides);
    let read_overrides = Arc::clone(&overrides);
    let directory_overrides = Arc::clone(&overrides);
    let entries_overrides = Arc::clone(&overrides);
    let stat_overrides = Arc::clone(&overrides);
    let realpath_overrides = Arc::clone(&overrides);
    let read_cache = tsrs_core::collections::SyncMap::<String, Option<String>>::default();
    let fs = wrapvfs::wrap(
        osvfs::fs(),
        wrapvfs::Replacements {
            file_exists: Some(Box::new(move |path| {
                overrides.contains_key(path) || osvfs::fs().file_exists(path)
            })),
            read_file: Some(Box::new(move |path| {
                if let Some(source) = read_overrides.get(path) {
                    return Some(source.clone());
                }
                // Source files are cached parsed and bound in `Shared::files`; keep raw reads only for configs/JSON.
                if !tspath::file_extension_is(path, tspath::EXTENSION_JSON) {
                    return osvfs::fs().read_file(path);
                }
                if let Some(source) = read_cache.load(path) {
                    return source;
                }
                let source = osvfs::fs().read_file(path);
                read_cache.store(path.to_owned(), source.clone());
                source
            })),
            directory_exists: Some(Box::new(move |path| {
                if !directory_overrides.is_empty() {
                    let prefix = format!("{}/", tspath::normalize_path(path).trim_end_matches('/'));
                    if directory_overrides.keys().any(|file| file.starts_with(&prefix)) {
                        return true;
                    }
                }
                osvfs::fs().directory_exists(path)
            })),
            get_accessible_entries: Some(Box::new(move |path| {
                let mut entries = osvfs::fs().get_accessible_entries(path);
                if !entries_overrides.is_empty() {
                    let prefix = format!("{}/", tspath::normalize_path(path).trim_end_matches('/'));
                    for file in entries_overrides.keys() {
                        if let Some(relative) = file.strip_prefix(&prefix) {
                            if let Some((directory, _)) = relative.split_once('/') {
                                entries.directories.push(directory.into());
                            } else {
                                entries.files.push(relative.into());
                            }
                        }
                    }
                    entries.files.sort_unstable();
                    entries.files.dedup();
                    entries.directories.sort_unstable();
                    entries.directories.dedup();
                }
                entries
            })),
            stat: Some(Box::new(move |path| {
                stat_overrides.get(path).map_or_else(
                    || osvfs::fs().stat(path),
                    |source| {
                        Some(tsrs_vfs::FileInfo {
                            name: path.into(),
                            size: i64::try_from(source.len()).unwrap(),
                            mode: tsrs_vfs::FileMode::None,
                            mod_time: None,
                        })
                    },
                )
            })),
            realpath: Some(Box::new(move |path| {
                // An editor or a test can hold a file that is not on the disk. The others have the same
                // path as without a text in memory, also below a link.
                if realpath_overrides.contains_key(path) && !osvfs::fs().file_exists(path) {
                    path.into()
                } else {
                    osvfs::fs().realpath(path)
                }
            })),
            ..Default::default()
        },
    );
    let fs: Arc<dyn FS> = Arc::new(bundled::wrap_fs(cachedvfs::from(Arc::new(fs))));
    let host = ConfigHost {
        fs: Arc::clone(&fs),
        cwd: cwd.clone(),
        shared: Arc::new(Shared { default_lib, ..Shared::default() }),
    };
    let request_region = tsrs_core::arena::Region::new_scratch(1 << 20);
    // The inferred program's loader regions: each tsconfig program has its own.
    let regions = RequestRegions::default();

    let indexes: FxHashMap<String, usize> = files
        .iter()
        .enumerate()
        .map(|(index, path)| (tspath::normalize_slashes(path), index))
        .collect();
    let mut names: Vec<&String> = indexes.keys().collect();
    names.sort_unstable();
    let visit = FileVisitor { indexes: &indexes, visitor };

    // Files whose project is not known yet, with the projects that are left to try
    let mut open: Vec<(String, VecDeque<(String, bool)>)> = Vec::new();
    let mut config_cache = FxHashMap::default();
    // Run discovery inside `worker_pool` so `tsrs_vfs::vfsmatch`'s `rayon::scope` reuses it instead of spawning
    // rayon's global thread pool alongside it.
    tsrs_compiler::worker_pool().install(|| {
        let _scope = request_region.enter();
        for path in names {
            let resolved = tspath::get_normalized_absolute_path(path, &cwd);
            open.push((path.clone(), find_projects(&resolved, &host, &mut config_cache)));
        }
    });
    let shared = Arc::clone(&host.shared);
    // What a worker allocates outside its programs' loader regions, such as a tsconfig whose discovery parse it
    // cannot reuse, goes to a scratch region of its own, kept until the request ends as the calling thread's is.
    let scratch = Mutex::new(Vec::new());
    let mut errors = Vec::new();
    let mut unmatched = Vec::new();
    // Of the program that ended last, until the next one starts
    let mut memory: Option<ProgramMemory> = None;
    // Most runs need one round. Another one follows if a program does not contain a file that it might contain.
    while !open.is_empty() {
        let mut programs: BTreeMap<String, Vec<(String, bool)>> = BTreeMap::new();
        let mut later = FxHashMap::default();
        for (path, mut projects) in std::mem::take(&mut open) {
            match projects.pop_front() {
                Some((config_path, candidate)) => {
                    programs.entry(config_path).or_default().push((path.clone(), candidate));
                    later.insert(path, projects);
                }
                None => unmatched.push(path),
            }
        }
        let programs: Vec<(String, Vec<(String, bool)>)> = programs.into_iter().collect();
        let configs: Vec<Mutex<Option<ParsedCommandLine>>> = programs
            .iter()
            .map(|(config_path, _)| {
                let key = tspath::to_path(
                    config_path,
                    &host.cwd,
                    host.fs.use_case_sensitive_file_names(),
                );
                let config = config_cache.remove(&key).flatten().filter(|config| {
                    config.config_name()
                        == tspath::get_normalized_absolute_path(config_path, &host.cwd)
                });
                Mutex::new(config)
            })
            .collect();
        let workers = threads.count.min(programs.len()).min(MAX_PROGRAM_THREADS);
        // The largest first, so that no thread is busy with it after all others are done
        let mut order: Vec<usize> = (0..programs.len()).collect();
        order.sort_by_key(|&index| (std::cmp::Reverse(programs[index].1.len()), index));
        let load_alone = threads.count == 1;
        drop(memory.take());
        shared.running.store(programs.len(), Ordering::Relaxed);
        let next = AtomicUsize::new(0);
        let linted: Vec<Mutex<Option<Linted>>> =
            programs.iter().map(|_| Mutex::new(None)).collect();
        std::thread::scope(|scope| {
            for i in 0..workers {
                std::thread::Builder::new()
                    .name(format!("lint-program-{i}"))
                    .stack_size(STACK_SIZE)
                    .spawn_scoped(scope, || {
                        let region = tsrs_core::arena::Region::new_scratch(1 << 20);
                        let entered = region.enter();
                        loop {
                            // Only hands out distinct indices. Results reach the caller through the `linted` mutexes
                            // and the scope's join.
                            let slot = next.fetch_add(1, Ordering::Relaxed);
                            let Some(&index) = order.get(slot) else {
                                break;
                            };
                            let (config_path, files) = &programs[index];
                            let config = configs[index].lock().unwrap().take();
                            let options = Options {
                                checkers: count_checkers(files.len(), programs.len()),
                                min_parallel_round_files: if load_alone {
                                    usize::MAX
                                } else if workers >= 4 {
                                    SHARED_POOL_MIN_PARALLEL_ROUND
                                } else {
                                    2
                                },
                            };
                            let result = visit_project(
                                config_path,
                                config,
                                files,
                                options,
                                &threads,
                                &fs,
                                &host,
                                &shared,
                                visit,
                            );
                            *linted[index].lock().unwrap() = Some(result);
                        }
                        drop(entered);
                        scratch.lock().unwrap().push(region);
                    })
                    .expect("failed to spawn a lint thread");
            }
        });
        for slot in linted {
            let project = slot.into_inner().unwrap().unwrap()?;
            errors.extend(project.errors);
            memory = memory.or(project.memory);
            for path in project.unmatched {
                let projects = later.remove(&path).unwrap_or_default();
                open.push((path, projects));
            }
        }
    }
    drop(config_cache);
    unmatched.sort_unstable();
    if !unmatched.is_empty() {
        drop(memory.take());
        let _scope = request_region.enter();
        let config = tsrs_tsoptions::new_parsed_command_line(
            P::new(CompilerOptions {
                allow_js: Tristate::True,
                module: ModuleKind::ES_NEXT,
                module_resolution: ModuleResolutionKind::BUNDLER,
                target: ScriptTarget::ES2022,
                jsx: JsxEmit::REACT_JSX,
                allow_importing_ts_extensions: Tristate::True,
                strict_null_checks: Tristate::True,
                strict_function_types: Tristate::True,
                source_map: Tristate::True,
                es_module_interop: Tristate::True,
                allow_non_ts_extensions: Tristate::True,
                resolve_json_module: Tristate::True,
                ..Default::default()
            }),
            unmatched.clone(),
            Vec::new(),
            tspath::ComparePathsOptions {
                current_directory: cwd.clone(),
                use_case_sensitive_file_names: fs.use_case_sensitive_file_names(),
            },
        );
        let options =
            Options { checkers: count_checkers(unmatched.len(), 1), min_parallel_round_files: 2 };
        let program = create_program(
            config,
            fs,
            &cwd,
            &cwd,
            false,
            options,
            Arc::clone(&regions.loaders),
            &shared,
        );
        visit_files(program.0, &unmatched, &threads, visit)?;
        memory = Some(ProgramMemory { _program: program, _regions: regions });
    }
    let memory = RunMemory {
        _program: memory,
        _scratch: scratch.into_inner().unwrap(),
        _request_region: request_region,
        _host: host,
    };
    Ok((errors, memory))
}

/// What a run holds until its end, in the order to free it.
struct RunMemory {
    _program: Option<ProgramMemory>,
    _scratch: Vec<tsrs_core::arena::Region>,
    _request_region: tsrs_core::arena::Region,
    _host: ConfigHost,
}

/// A program and what it points to, in the order to free them.
struct ProgramMemory {
    _program: ProgramOwner,
    _regions: RequestRegions,
}

#[derive(Clone, Copy)]
struct FileVisitor<'v> {
    indexes: &'v FxHashMap<String, usize>,
    visitor: &'v dyn Visitor,
}

/// What came out of one project.
struct VisitedProject {
    errors: Vec<ConfigError>,
    /// Files that the program turned out not to contain.
    unmatched: Vec<String>,
    /// Set for the project that ended last. The memory of the others is free by then.
    memory: Option<ProgramMemory>,
}

type Linted = Result<VisitedProject, String>;

const SHARED_POOL_MIN_PARALLEL_ROUND: usize = 128;
const MAX_PROGRAM_THREADS: usize = 32;
/// More files for each checker keep more threads waiting at the end. Fewer files make more checkers, and each
/// one works out the types of the libraries again.
const FILES_PER_CHECKER: usize = 24;
const MAX_CHECKERS: usize = 32;

/// The number of checkers for the files of one program.
///
/// It only depends on the files. The type of a variable that uses itself depends on the questions that the checker
/// got before, so on another computer or with another `--threads` a rule would find something else.
fn count_checkers(files: usize, programs: usize) -> usize {
    // A few files are worth more threads if there is nothing else to do
    let least = (4 / programs).max(1);
    (files / FILES_PER_CHECKER).clamp(least, MAX_CHECKERS).min(files.max(1))
}

/// How to load one program.
#[derive(Clone, Copy)]
struct Options {
    checkers: usize,
    /// So many files that depend on each other in no way go to the threads of `tsrs` together.
    min_parallel_round_files: usize,
}

/// Lets only so many checkers run at the same time, over all programs of a run.
struct Threads {
    count: usize,
    free: Mutex<usize>,
    freed: Condvar,
}

impl Threads {
    fn new(count: usize) -> Self {
        Self { count, free: Mutex::new(count), freed: Condvar::new() }
    }

    /// Waits until a checker may run. The next one may after the answer is dropped, also by a panic.
    fn wait(&self) -> RunningChecker<'_> {
        let mut free = self.freed.wait_while(self.free.lock().unwrap(), |free| *free == 0).unwrap();
        *free -= 1;
        RunningChecker(self)
    }
}

/// See [`Threads::wait`].
struct RunningChecker<'t>(&'t Threads);

impl Drop for RunningChecker<'_> {
    fn drop(&mut self) {
        *self.0.free.lock().unwrap() += 1;
        self.0.freed.notify_one();
    }
}

/// Visits the files of one `tsconfig.json`, or returns its errors.
#[expect(clippy::too_many_arguments, reason = "the request state each program reads")]
fn visit_project(
    config_path: &str,
    discovered: Option<ParsedCommandLine>,
    files: &[(String, bool)],
    options: Options,
    threads: &Threads,
    fs: &Arc<dyn FS>,
    host: &ConfigHost,
    shared: &Arc<Shared>,
    visit: FileVisitor<'_>,
) -> Linted {
    let regions = RequestRegions::default();
    let (config, diagnostics) = discovered.map_or_else(
        || {
            tsrs_tsoptions::get_parsed_command_line_of_config_file(
                config_path,
                None,
                None,
                host,
                Some(&*host.shared),
            )
        },
        |config| (Some(config), Vec::new()),
    );
    // A candidate is a file that only might belong to this project
    let describe = |diagnostics: &[P<TsDiagnostic>]| -> Vec<ConfigError> {
        let has_direct_files = files.iter().any(|(_, candidate)| !candidate);
        let diagnostics = diagnostics.iter().filter(|_| has_direct_files);
        diagnostics.map(|it| describe_error(*it, config_path)).collect()
    };
    let config = match config {
        Some(config) if diagnostics.is_empty() => config,
        _ if diagnostics.is_empty() => {
            return Err(format!("couldn't read tsconfig at {config_path}"));
        }
        _ => {
            let candidates = files.iter().filter(|(_, candidate)| *candidate);
            let unmatched = candidates.map(|(name, _)| name.clone()).collect();
            return Ok(VisitedProject { errors: describe(&diagnostics), unmatched, memory: None });
        }
    };
    // typescript-eslint goes on after a wrong option or an `extends` that nobody finds, with the
    // options that it could read. The error is still worth a line in the output.
    let errors = describe(&config.errors);
    let program = create_program(
        config,
        Arc::clone(fs),
        &tspath::get_directory_path(config_path),
        &host.cwd,
        true,
        options,
        Arc::clone(&regions.loaders),
        shared,
    );
    let mut unmatched = Vec::new();
    let mut program_files = Vec::with_capacity(files.len());
    for (name, candidate) in files {
        // The source of a referenced project belongs to that one
        let is_member =
            |file: P<SourceFile>| !program.0.is_source_from_project_reference(file.path());
        if *candidate && !program.0.get_source_file(name).is_some_and(is_member) {
            unmatched.push(name.clone());
        } else {
            program_files.push(name.clone());
        }
    }
    // Options that do not fit together only matter to a compiler, for example `allowJs` without a place
    // to write to. typescript-eslint does not look at them either.
    if !program_files.is_empty() {
        visit_files(program.0, &program_files, threads, visit)?;
    }
    let memory = ProgramMemory { _program: program, _regions: regions };
    let is_last = shared.running.fetch_sub(1, Ordering::Relaxed) == 1;
    Ok(VisitedProject { errors, unmatched, memory: is_last.then_some(memory) })
}

/// The numbers of the files of each checker, in the order to visit them. The checker with the most work is first.
///
/// `visit_files` calls it. The pool keeps files that import each other on one checker, because each checker works
/// out the types of the other files anew.
fn group_files(program: &Program, files: &[P<SourceFile>]) -> Vec<Vec<usize>> {
    let number_of: FxHashMap<P<SourceFile>, usize> = program
        .get_source_files()
        .iter()
        .enumerate()
        .map(|(number, file)| (*file, number))
        .collect();
    let checker_of = &program.pool().state().associations;
    let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (index, file) in files.iter().enumerate() {
        groups.entry(checker_of[number_of[file]]).or_default().push(index);
    }
    let mut groups: Vec<Vec<usize>> = groups.into_values().collect();
    groups.sort_by_cached_key(|group| {
        std::cmp::Reverse(group.iter().map(|index| files[*index].node_count.get()).sum::<usize>())
    });
    groups
}

/// Visits files with the checkers of the program. A thread takes all files of a checker before it goes on with the
/// next one, so each checker gets the same questions in the same order in every run.
fn visit_files(
    program: &'static Program,
    names: &[String],
    threads: &Threads,
    visit: FileVisitor<'_>,
) -> Result<(), String> {
    program.bind_source_files();
    let files = names
        .iter()
        .map(|name| {
            program
                .get_source_file(name)
                .ok_or_else(|| format!("Expected file '{name}' to be in program"))
        })
        .collect::<Result<Vec<P<SourceFile>>, String>>()?;
    let project_values = Arc::new(ProjectValues::default());
    let mut groups = group_files(program, &files);
    let FileVisitor { indexes, visitor } = visit;
    let indexes: Vec<usize> = names.iter().map(|name| indexes[name]).collect();
    let needs_project = visitor.needs_project(&indexes);
    if needs_project {
        // The checker with the least work takes the project too, which can be more work than all its files
        groups.rotate_right(1);
    }
    // No file is type-checked first, because typescript-eslint does not do it either
    let visit_group = |number: usize, visit: &(dyn Fn(&TypeServices, usize) + Sync)| {
        let group = &groups[number];
        let mut checker =
            program.get_type_checker_for_file_exclusive(&Context::default(), files[group[0]]);
        for &index in group {
            // SAFETY: the visitor only gets a reference, so the value ends with this call
            let types = unsafe {
                TypeServices::new(program, &mut checker, files[index], Arc::clone(&project_values))
            };
            visit(&types, index);
        }
    };
    visit_groups(groups.len(), threads, &|number| {
        visit_group(number, &|types, index| {
            if needs_project && index == groups[0][0] {
                visitor.visit_project(types);
            }
            visitor.visit_file(types, indexes[index]);
        });
    });
    if needs_project {
        visit_groups(groups.len(), threads, &|number| {
            visit_group(number, &|types, index| {
                visitor.visit_file_with_project(types, indexes[index]);
            });
        });
    }
    Ok(())
}

/// Calls `visit` with the number of each group, on as many threads as the run may use.
fn visit_groups(groups: usize, threads: &Threads, visit: &(dyn Fn(usize) + Sync)) {
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        let start = |_| {
            std::thread::Builder::new()
                .name("checker".into())
                .stack_size(STACK_SIZE)
                .spawn_scoped(scope, || {
                    tsrs_ast::use_id_blocks();
                    loop {
                        let number = next.fetch_add(1, Ordering::Relaxed);
                        if number >= groups {
                            break;
                        }
                        let _running = threads.wait();
                        visit(number);
                    }
                })
                .expect("failed to start a checker thread")
        };
        let running: Vec<_> = (0..threads.count.min(groups)).map(start).collect();
        for thread in running {
            thread.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        }
    });
}

fn describe_error(diagnostic: P<TsDiagnostic>, config_path: &str) -> ConfigError {
    let mut message = Vec::new();
    tsrs_compiler::diagnosticwriter::write_flattened_diagnostic_message(
        &mut message,
        diagnostic,
        "\n",
    );
    ConfigError {
        path: diagnostic
            .file()
            .map_or_else(|| config_path.to_owned(), |file| file.file_name().to_owned()),
        message: String::from_utf8_lossy(&message).into_owned(),
        range: diagnostic.pos().zip(diagnostic.end()),
    }
}

#[expect(clippy::too_many_arguments, reason = "program construction parameters")]
fn create_program(
    mut config: ParsedCommandLine,
    fs: Arc<dyn FS>,
    cwd: &str,
    request_cwd: &str,
    references: bool,
    options: Options,
    loader_regions: Arc<tsrs_compiler::ProgramRegions>,
    shared: &Arc<Shared>,
) -> ProgramOwner {
    // A project can ask for fewer checkers, to save memory
    let checkers = i64::try_from(options.checkers).unwrap();
    let compiler_options = config.compiler_options().unwrap();
    let checkers = compiler_options.checkers.map_or(checkers, |most| most.min(checkers));
    config.parsed_config.compiler_options =
        Some(P::new(CompilerOptions { checkers: Some(checkers), ..(*compiler_options).clone() }));
    let config = P::new(config);
    let package_json_cache = shared.package_json_cache(request_cwd, &*fs);
    // As in the CLI, `TSRS_LIB_PATH` overrides where the default libraries are read from.
    let default_lib = shared.default_lib.clone().unwrap_or_else(bundled::default_lib_path);
    let host = tsrs_compiler::new_compiler_host(
        cwd,
        fs,
        &default_lib,
        Some(Arc::clone(shared) as Arc<dyn ExtendedConfigCache + Send>),
        None,
        None,
    );
    // Built here, not lazily inside a shared file's region.
    config.file_names_by_path();
    let host = Arc::new(Host { host, shared: Arc::clone(shared), config });
    let min_parallel_round_files = options.min_parallel_round_files;
    let mut options = ProgramOptions::new(config, host);
    options.min_parallel_round_files = min_parallel_round_files;
    options.use_source_of_project_reference = references;
    options.regions = Some(loader_regions);
    // The checkers' memory goes back with the program (`free_unshared_program`), before the next program's is built.
    options.checker_regions = true;
    // A content mapper changes the files a resolution sees, so its program keeps its resolutions to itself.
    let shared_resolutions = config.content_mappers().is_empty().then(|| {
        let mut project_references: Vec<&str> =
            config.resolved_project_reference_paths().iter().map(String::as_str).collect();
        project_references.sort_unstable();
        // Whether referenced projects' sources stand in for their outputs decides the resolution host.
        let sources_for_references = references
            && !config
                .compiler_options()
                .unwrap()
                .disable_source_of_project_reference_redirect
                .is_true();
        format!("{sources_for_references} {project_references:?}")
    });
    // Project references and content mappers can change which files the resolver sees.
    let reuse_types = config.project_references().is_empty()
        && config.content_mappers().is_empty()
        && config.compiler_options().unwrap().types.is_some();
    let shared = Arc::clone(shared);
    options.create_module_resolver = Some(Arc::new(move |mut resolver_options| {
        resolver_options.package_json_cache = Some(package_json_cache);
        if let Some(references) = &shared_resolutions {
            resolver_options.shared_module_resolution_cache =
                Some(shared.module_resolution_cache(&resolver_options, references));
        }
        let mut resolver = tsrs_module::new_resolver(resolver_options);
        if reuse_types
            && let Some(directives) =
                shared.type_directives.lock().unwrap().remove(config.config_name())
        {
            resolver.type_ref_directive_resolution_cache = directives.resolutions;
        }
        Box::new(resolver)
    }));
    let program = tsrs_compiler::new_program(&Context::default(), options)
        .expect("a program without cancellation is always created");
    ProgramOwner(program)
}

/// Number of processor cores.
fn cores() -> usize {
    std::thread::available_parallelism().map_or(1, std::num::NonZero::get)
}

struct TypeDirectives {
    files: FxHashSet<tspath::Path>,
    resolutions: tsrs_module::TypeRefDirectiveResolutionCache,
}

struct TypeDirectiveHost<'a> {
    fs: &'a dyn FS,
    directory: &'a str,
}

impl tsrs_module::ResolutionHost for TypeDirectiveHost<'_> {
    fn fs(&self) -> &dyn FS {
        self.fs
    }

    fn get_current_directory(&self) -> &str {
        self.directory
    }
}

// Mirror the file loader's automatic type directives: a name may resolve through typeRoots,
// a package, or an extensionless path. Only the configured program can confirm membership.
fn resolve_type_directives(host: &ConfigHost, options: P<CompilerOptions>) -> TypeDirectives {
    let directory = tspath::get_directory_path(&options.config_file_path);
    let containing_file =
        tspath::combine_paths(&directory, &[tsrs_module::INFERRED_TYPES_CONTAINING_FILE]);
    let resolution_host = TypeDirectiveHost { fs: &*host.fs, directory: &directory };
    let mut resolver_options = tsrs_module::ResolverOptions::new(&resolution_host, options);
    resolver_options.package_json_cache =
        Some(host.shared.package_json_cache(&host.cwd, &*host.fs));
    let resolver = tsrs_module::new_resolver(resolver_options);
    let files = tsrs_module::get_automatic_type_directive_names(&options, &directory, &*host.fs)
        .into_iter()
        .filter_map(|name| {
            let (resolved, _) = resolver.resolve_type_reference_directive(
                &name,
                &containing_file,
                ModuleKind::NONE,
                None,
            );
            resolved.is_resolved().then(|| {
                tspath::to_path(
                    resolved.resolved_file_name,
                    &directory,
                    host.fs.use_case_sensitive_file_names(),
                )
            })
        })
        .collect();
    TypeDirectives { files, resolutions: resolver.type_ref_directive_resolution_cache }
}

/// Lists the projects that a file can belong to, the way the project service of TypeScript picks the
/// default project of an open file.
///
/// The closest `tsconfig.json` comes first. A project owns each file that its program contains, also one
/// that only another file imports. A `composite` project and one that is only referenced own nothing but
/// what `include` and `files` match. After those, an extension-shadowed file and a declaration that
/// `compilerOptions.types` finds have a last chance.
///
/// @returns Paths of `tsconfig.json` files in the order to try. With `true`, only the program knows
/// whether it contains the file.
fn find_projects(
    file: &str,
    host: &ConfigHost,
    configs: &mut FxHashMap<tspath::Path, Option<ParsedCommandLine>>,
) -> VecDeque<(String, bool)> {
    let mut projects = VecDeque::new();
    let mut next = compute_config_file_name(file, false, host);
    let mut visited = FxHashSet::default();
    let file_path = tspath::to_path(file, &host.cwd, host.fs.use_case_sensitive_file_names());
    let mut shadowed_match: Option<String> = None;
    let declaration = tspath::is_declaration_file_name(file);
    let mut type_configs = Vec::new();
    while let Some(config_path) = next {
        let mut queue = VecDeque::from([config_path.clone()]);
        let mut disable_solution_searching = false;
        while let Some(path) = queue.pop_front() {
            if !visited.insert(path.clone()) {
                continue;
            }
            let config_path_key =
                tspath::to_path(&path, &host.cwd, host.fs.use_case_sensitive_file_names());
            let config = configs.entry(config_path_key).or_insert_with(|| {
                let (config, diagnostics) = tsrs_tsoptions::get_parsed_command_line_of_config_file(
                    &path,
                    None,
                    None,
                    host,
                    Some(&*host.shared),
                );
                if !diagnostics.is_empty() {
                    return None;
                }
                config.filter(|config| {
                    config.config_file.is_none_or(|file| file.source_file.diagnostics().is_empty())
                })
            });
            if let Some(config) = config {
                if path == config_path {
                    disable_solution_searching = config
                        .compiler_options()
                        .is_some_and(|options| options.disable_solution_searching.is_true());
                }
                if !config.file_names().is_empty()
                    && (config
                        .compiler_options()
                        .is_none_or(|options| !options.composite.is_true())
                        || config.possibly_matches_file_name(file))
                {
                    if config.file_names_by_path().contains_key(&file_path) {
                        projects.push_back((path, false));
                        return projects;
                    }
                    let is_composite = config
                        .compiler_options()
                        .is_some_and(|options| options.composite.is_true());
                    if path == config_path && !is_composite {
                        projects.push_back((path.clone(), true));
                    }
                    if shadowed_match.is_none()
                        && config.extension_shadowed_file_names_by_path().contains_key(&file_path)
                    {
                        shadowed_match = Some(path);
                    }
                }
                if declaration
                    && !config.file_names().is_empty()
                    && let Some(options) = config.compiler_options()
                    && options.types.as_ref().is_some_and(|types| !types.is_empty())
                {
                    type_configs.push(options);
                }
                queue.extend(config.resolved_project_reference_paths().iter().cloned());
            }
        }
        if disable_solution_searching {
            break;
        }
        next = compute_config_file_name(&config_path, true, host);
    }
    if let Some(path) = shadowed_match {
        projects.push_back((path, true));
        return projects;
    }
    // Only resolve types for otherwise unmatched declarations, once per config per request.
    for options in type_configs {
        let path = &options.config_file_path;
        let mut cache = host.shared.type_directives.lock().unwrap();
        let directives =
            cache.entry(path.clone()).or_insert_with(|| resolve_type_directives(host, options));
        if directives.files.contains(&file_path) {
            projects.push_back((path.clone(), true));
            return projects;
        }
    }
    projects
}

fn compute_config_file_name(file: &str, skip_directory: bool, host: &ConfigHost) -> Option<String> {
    let mut directory = tspath::get_directory_path(file);
    let mut skip_tsconfig = skip_directory;
    let mut skip_jsconfig = skip_directory && !file.ends_with("/tsconfig.json");
    loop {
        for (name, skip) in [("tsconfig.json", skip_tsconfig), ("jsconfig.json", skip_jsconfig)] {
            if !skip {
                let path = tspath::combine_paths(&directory, &[name]);
                if host.fs.file_exists(&path) {
                    return Some(path);
                }
            }
        }
        if directory.ends_with("/node_modules") {
            return None;
        }
        let parent = tspath::get_directory_path(&directory);
        if parent == directory {
            return None;
        }
        directory = parent;
        skip_tsconfig = false;
        skip_jsconfig = false;
    }
}
