use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    thread::JoinHandle,
};

use rayon::prelude::*;
use rustc_hash::FxHashMap;

use oxc_allocator::Allocator;
use oxc_ast::ast::Program;
use oxc_diagnostics::{DiagnosticSender, DiagnosticService, Error, OxcDiagnostic};
use oxc_parser::{ParseOptions, Source, config::RuntimeParserConfig};
use oxc_semantic::SemanticBuilder;
use oxc_span::{SourceType, Span};
use oxc_type_aware::{ConfigError, Request, TypeServices, Visitor};

use crate::{
    ConfigStore, DirectivesStore, DisableDirectives, Fixer, LintOptions, Linter, Message,
    RuntimeFileSystem,
    context::{ContextSubHost, ContextSubHostOptions},
    eslint_parity::{
        self, rules::laststance_react_next::no_single_use_hook_file::NoSingleUseHookFile,
    },
    module_record::ModuleRecord,
    suppression::DiffManager,
};

const BYTE_ORDER_MARK: char = '\u{feff}';

/// Runs the rules that read TypeScript types.
///
/// `LintRunner` owns one next to the regular `LintService`. It exists only if the config turns on
/// a rule declared with `types`.
pub struct TypeAwareLinter {
    linter: Linter,
}

/// Messages of all files, before disable comments are applied.
#[derive(Default)]
pub struct TypeAwareOutput {
    pub messages: FxHashMap<PathBuf, Vec<Message>>,
    pub config_errors: Vec<ConfigError>,
}

/// A run that [`TypeAwareLinter::start`] started.
pub struct TypeAwareRun {
    thread: JoinHandle<()>,
    output: mpsc::Receiver<Result<TypeAwareOutput, String>>,
    cwd: PathBuf,
}

impl TypeAwareRun {
    /// Waits for the types, then reports what the rules found and writes their fixes.
    ///
    /// `LintRunner::lint_files` calls it after the regular pass, which collects the disable
    /// comments.
    ///
    /// # Errors
    /// Returns a text if TypeScript cannot load a file.
    ///
    /// # Panics
    /// Panics if a rule panicked.
    pub fn finish(
        self,
        directives: &DirectivesStore,
        tx_error: &DiagnosticSender,
        file_system: &(dyn RuntimeFileSystem + Sync + Send),
        diff_manager: &DiffManager,
    ) -> Result<(), String> {
        let Ok(output) = self.output.recv() else {
            // The thread ends without an output only if a rule panicked
            std::panic::resume_unwind(self.thread.join().unwrap_err());
        };
        let TypeAwareOutput { messages, config_errors } = output?;
        for error in config_errors {
            let mut diagnostic = OxcDiagnostic::error("Invalid tsconfig")
                .with_error_code("typescript", "tsconfig-error")
                .with_help(error.message);
            if let Some((start, end)) = error.range {
                diagnostic = diagnostic.with_label(Span::new(start, end));
            }
            let source_text = std::fs::read_to_string(&error.path).unwrap_or_default();
            let path = PathBuf::from(error.path);
            let reports = DiagnosticService::wrap_diagnostics(
                &self.cwd,
                &path,
                &source_text,
                vec![diagnostic],
            );
            tx_error.send(reports).expect("Failed to send diagnostics");
        }
        let mut messages: Vec<_> = messages.into_iter().collect();
        messages.sort_unstable_by(|(a, _), (b, _)| a.cmp(b));
        // Each file is read again here, and all threads are free by now
        let reports: Vec<Vec<Error>> = messages
            .into_par_iter()
            .map(|(path, mut found)| {
                let mut reports = vec![];
                // TypeScript also reads UTF-16. The regular pass reports that Oxc cannot read the file
                let Ok(source_text) = std::fs::read_to_string(&path) else { return reports };
                // The text of TypeScript starts after the byte order mark, a fix changes the whole file
                if source_text.starts_with(BYTE_ORDER_MARK) {
                    for message in &mut found {
                        #[expect(
                            clippy::cast_possible_truncation,
                            reason = "a character has at most 4 bytes"
                        )]
                        message.move_offset(BYTE_ORDER_MARK.len_utf8() as u32);
                    }
                }
                let found = directives.without_disabled(&path, found);
                let source_type = SourceType::from_path(&path)
                    .ok()
                    .map(|it| if it.is_javascript() { it.with_jsx(true) } else { it });
                let fixed = Fixer::new(&source_text, found, source_type).fix();
                if fixed.fixed
                    && let Err(error) = file_system.write_file(&path, &fixed.fixed_code)
                {
                    let error =
                        format!("Failed to write file {} with error \"{error}\"", path.display());
                    reports.push(OxcDiagnostic::error(error).into());
                }
                let left = if diff_manager.skip() {
                    fixed.messages
                } else {
                    diff_manager.collect_file(&path, &self.cwd, fixed.messages)
                };
                let text = if fixed.fixed { &*fixed.fixed_code } else { &source_text };
                let left = left.into_iter().map(Into::into).collect();
                reports.extend(DiagnosticService::wrap_diagnostics(&self.cwd, &path, text, left));
                reports
            })
            .collect();
        for reports in reports.into_iter().filter(|reports| !reports.is_empty()) {
            tx_error.send(reports).expect("Failed to send diagnostics");
        }
        Ok(())
    }
}

impl TypeAwareLinter {
    /// Returns `None` if no rule of the config reads types.
    pub fn new(options: LintOptions, config: &ConfigStore, cwd: &Path) -> Option<Self> {
        config
            .has_rule(eslint_parity::needs_types)
            .then(|| Self { linter: Linter::new(options, config.clone(), None).with_cwd(cwd) })
    }

    /// Starts to lint `files` on another thread, so the regular pass can run at the same time.
    ///
    /// # Panics
    /// Panics if the thread cannot start.
    pub fn start(self, files: &[Arc<OsStr>], cwd: &Path) -> TypeAwareRun {
        let request = Request {
            files: lintable(files),
            cwd: cwd.to_string_lossy().into_owned(),
            // The size of the pool that `--threads` sets
            threads: Some(rayon::current_num_threads()),
            ..Request::default()
        };
        let (sender, output) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            self.lint_then(request, |output| {
                // Nobody waits any more if the regular pass panicked
                let _ = sender.send(output);
            });
        });
        TypeAwareRun { thread, output, cwd: cwd.to_path_buf() }
    }

    /// Lints files whose text comes from an editor.
    ///
    /// # Errors
    /// Returns a text if TypeScript cannot load a file.
    pub fn lint_source(
        &self,
        files: &[Arc<OsStr>],
        file_system: &(dyn RuntimeFileSystem + Sync + Send),
        directives: &DirectivesStore,
        cwd: &Path,
    ) -> Result<Vec<Message>, String> {
        let allocator = Allocator::default();
        let files = lintable(files);
        let mut source_overrides = FxHashMap::default();
        for file in &files {
            let text = file_system
                .read_source(Path::new(file), SourceType::default(), &allocator)
                .ok()
                .and_then(|source| source.into_str().ok())
                .ok_or_else(|| format!("Failed to read source text for file: {file}"))?;
            source_overrides.insert(file.clone(), text.to_string());
        }
        let cwd = cwd.to_string_lossy().into_owned();
        let output = self.lint(Request { files, source_overrides, cwd, ..Request::default() })?;
        Ok(output
            .messages
            .into_iter()
            .flat_map(|(path, messages)| directives.without_disabled(&path, messages))
            .collect())
    }

    /// Lints all files with one TypeScript analysis.
    ///
    /// # Errors
    /// Returns a text if TypeScript cannot load a file.
    pub fn lint(&self, request: Request) -> Result<TypeAwareOutput, String> {
        let mut result = Ok(TypeAwareOutput::default());
        self.lint_then(request, |output| result = output);
        result
    }

    /// Gives the output to `finish`, and frees the memory of the TypeScript analysis after that.
    fn lint_then(
        &self,
        request: Request,
        finish: impl FnOnce(Result<TypeAwareOutput, String>) + Send,
    ) {
        let paths = request.files.iter().map(PathBuf::from).collect();
        let pass = TypedPass { linter: self, paths, messages: Mutex::default() };
        oxc_type_aware::run(request, &pass, |result| {
            finish(result.map(|config_errors| {
                let messages = std::mem::take(&mut *pass.messages.lock().unwrap());
                TypeAwareOutput { messages, config_errors }
            }));
        });
    }

    /// @param `with_project` - Whether to run the rules that need the whole project, or the others.
    fn lint_file(&self, path: &Path, types: &TypeServices, with_project: bool) -> Vec<Message> {
        let Ok(guess) = SourceType::from_path(path) else { return vec![] };
        let guess = if guess.is_javascript() { guess.with_jsx(true) } else { guess };
        let allocator = Allocator::default();
        let text = types.file.text();
        // The original gets its syntax tree from TypeScript here, which reads `await (x)` as a call in a
        // script. Each file is one of the two there. `.cjs` and `.cts` files count as modules, and so do
        // all others with `moduleDetection: "force"`
        let mut attempts = vec![guess.with_unambiguous(true), guess.with_module(true)];
        if types.file.external_module_indicator().is_some() {
            attempts.reverse();
        }
        if self.linter.eslint_parity() && guess.is_javascript() {
            // The parser of typescript-eslint also reads types in a `.js` file
            attempts.extend(attempts.clone().iter().map(|it| it.with_typescript(true)));
        }
        // The regular pass reports the syntax errors
        let Some(sub_host) = attempts
            .into_iter()
            .find_map(|source_type| self.parse(path, text, source_type, &allocator))
        else {
            return vec![];
        };
        #[cfg(any(test, feature = "eslint_parity_cases"))]
        if has_call_of_await(&sub_host, types) {
            let diagnostic = OxcDiagnostic::error(format!("{UNPARSED}TypeScript calls `await`"));
            return vec![Message::new(diagnostic, crate::PossibleFixes::None)];
        }
        self.linter.run_with_types(path, sub_host, &allocator, types, with_project)
    }

    /// Returns `None` if the text has a syntax error.
    fn parse<'a>(
        &self,
        path: &Path,
        text: &'a str,
        source_type: SourceType,
        allocator: &'a Allocator,
    ) -> Option<ContextSubHost<'a>> {
        let parsed = Source::from_str(text, source_type, allocator).parse_with_config(
            ParseOptions {
                parse_regular_expression: true,
                allow_return_outside_function: true,
                build_module_record: true,
                ..self.linter.parity_parse_options(path, source_type)
            },
            RuntimeParserConfig::new(self.linter.needs_tokens(text.as_bytes())),
        );
        // ESLint's own parser refuses a `.js` file with such an error, and the regular pass reports it
        let adds_types = source_type.is_typescript()
            && SourceType::from_path(path).is_ok_and(SourceType::is_javascript);
        let accepts = |errors: &[OxcDiagnostic], program: &Program| {
            !adds_types && self.linter.accepts_errors(path, source_type, errors, program)
        };
        if !parsed.diagnostics.is_empty()
            && (parsed.fatal_error || !accepts(&parsed.diagnostics, &parsed.program))
        {
            return None;
        }
        let program: &Program = allocator.alloc(parsed.program);
        let built = SemanticBuilder::new_linter().with_check_syntax_error(true).build(program);
        if !built.diagnostics.is_empty() && !accepts(&built.diagnostics, program) {
            return None;
        }
        let module_record =
            ModuleRecord::new(path, parsed.module_record.as_ref()?, &built.semantic);
        Some(ContextSubHost::new(
            built.semantic,
            Arc::new(module_record),
            0,
            ContextSubHostOptions {
                parser_tokens: parsed.tokens.into_boxed_slice(),
                applies_disable_comments: false,
                ..ContextSubHostOptions::default()
            },
        ))
    }
}

/// Runs the rules on the files of one run, and collects what they report.
struct TypedPass<'l> {
    linter: &'l TypeAwareLinter,
    paths: Vec<PathBuf>,
    messages: Mutex<FxHashMap<PathBuf, Vec<Message>>>,
}

impl TypedPass<'_> {
    fn lint(&self, types: &TypeServices, index: usize, with_project: bool) {
        let path = &self.paths[index];
        let lint = || self.linter.lint_file(path, types, with_project);
        #[cfg(not(any(test, feature = "eslint_parity_cases")))]
        let found = lint();
        // One run lints many cases, so a panic must only cost the case that caused it
        #[cfg(any(test, feature = "eslint_parity_cases"))]
        let found = catch_panic(lint);
        if !found.is_empty() {
            self.messages.lock().unwrap().entry(path.clone()).or_default().extend(found);
        }
    }
}

impl Visitor for TypedPass<'_> {
    fn needs_project(&self, indexes: &[usize]) -> bool {
        let config = &self.linter.linter.config;
        // Few configs have such a rule, and to resolve the config of each file takes time
        config.has_rule(eslint_parity::needs_project)
            && indexes.iter().any(|index| {
                config.resolve(&self.paths[*index]).rules.iter().any(|(rule, config)| {
                    eslint_parity::needs_project(rule) && config.severity.is_warn_deny()
                })
            })
    }

    fn visit_project(&self, types: &TypeServices) {
        let analyze = || drop(NoSingleUseHookFile::analyze(types));
        #[cfg(not(any(test, feature = "eslint_parity_cases")))]
        analyze();
        // The rule asks again, and panics then
        #[cfg(any(test, feature = "eslint_parity_cases"))]
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(analyze));
    }

    fn visit_file(&self, types: &TypeServices, index: usize) {
        self.lint(types, index, false);
    }

    fn visit_file_with_project(&self, types: &TypeServices, index: usize) {
        #[cfg(not(any(test, feature = "eslint_parity_cases")))]
        let has_report = NoSingleUseHookFile::has_report(types);
        #[cfg(any(test, feature = "eslint_parity_cases"))]
        let has_report = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            NoSingleUseHookFile::has_report(types)
        }))
        .unwrap_or(true);
        if has_report {
            self.lint(types, index, true);
        }
    }
}

/// Text in front of the message that stands for a file that Oxc and TypeScript read in two ways.
#[cfg(any(test, feature = "eslint_parity_cases"))]
pub const UNPARSED: &str = "unparsed: ";

/// Whether TypeScript reads an `await (x)` as a call where Oxc waits for a value.
///
/// In a file without imports TypeScript decides this for each `await`. Oxc decides it once for the
/// file, so one `await x` changes how it reads the others. No rule can make up for that.
#[cfg(any(test, feature = "eslint_parity_cases"))]
fn has_call_of_await(sub_host: &ContextSubHost<'_>, types: &TypeServices) -> bool {
    sub_host.semantic().nodes().iter().any(|node| {
        matches!(node.kind(), oxc_ast::AstKind::AwaitExpression(_))
            // The call can end where an outer `await` ends, so the start has to be the same
            && {
                let span = oxc_span::GetSpan::span(&node.kind());
                types
                    .ts_node_of_span(span, oxc_type_aware::ast::Kind::AwaitExpression)
                    .is_none_or(|found| types.start_of(found) != span.start)
            }
    })
}

/// Text in front of the message that stands for a panic.
#[cfg(any(test, feature = "eslint_parity_cases"))]
pub const PANIC: &str = "panicked: ";

#[cfg(any(test, feature = "eslint_parity_cases"))]
fn catch_panic(lint: impl FnOnce() -> Vec<Message>) -> Vec<Message> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(lint)).unwrap_or_else(|panic| {
        let text = panic
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| panic.downcast_ref::<&str>().map(ToString::to_string))
            .unwrap_or_default();
        let diagnostic = OxcDiagnostic::error(format!("{PANIC}{text}"));
        vec![Message::new(diagnostic, crate::PossibleFixes::None)]
    })
}

/// Paths that TypeScript can read. `.vue` and similar files are left out.
fn lintable(files: &[Arc<OsStr>]) -> Vec<String> {
    files
        .iter()
        .filter(|path| SourceType::from_path(Path::new(path)).is_ok())
        .map(|path| path.to_string_lossy().into_owned())
        .collect()
}

/// Removes the messages that a comment such as `eslint-disable-line` turns off.
///
/// Call it with what the regular pass collected, and not with a copy. The comment then counts as used, and
/// nobody reports or deletes it.
pub fn without_disabled(
    messages: Vec<Message>,
    directives: Option<&DisableDirectives>,
) -> Vec<Message> {
    let Some(directives) = directives else { return messages };
    let is_disabled = |message: &Message| {
        let code = &message.error.code;
        let (plugin, rule) = (code.scope.as_deref(), code.number.as_deref());
        // A report about the compiler options has line 0 in the originals, in front of all comments
        message.span != Span::empty(0)
            && directives.contains_like_eslint(
                plugin.unwrap_or_default(),
                rule.unwrap_or_default(),
                message.span.start,
            )
    };
    messages.into_iter().filter(|message| !is_disabled(message)).collect()
}
