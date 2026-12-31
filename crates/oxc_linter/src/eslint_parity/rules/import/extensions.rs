use rustc_hash::FxHashMap;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;

use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        import::{Original, PatternOptions},
        import_file::ImportContext,
        import_requests::{ModuleOptions, Request, RequestFilter, is_type_only},
        import_resolve::Resolved,
        import_type::{is_built_in, is_scoped},
        minimatch::{GlobOptions, Minimatch},
        node_path::{basename, extname},
    },
    fixer::RuleFixer,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct Extensions(Box<ExtensionsRule>);

/// Whether an import has to name the extension of the file.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Modifier {
    Always,
    /// Like `always`, but not for packages.
    IgnorePackages,
    #[default]
    Never,
}

/// The first or the second option.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Config {
    Modifier(Modifier),
    Options(Box<Options>),
    /// Settings by extension, where one has the name of an option, as in `{ "fix": "never" }`.
    Extensions(FxHashMap<String, Modifier>),
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct Options {
    /// Settings by extension, such as `{ "js": "never" }`.
    pattern: Option<FxHashMap<String, Modifier>>,
    /// Leave packages alone.
    ignore_packages: Option<bool>,
    /// Check `import type` as well.
    check_type_imports: Option<bool>,
    /// Treat an import of the own package as a package. Only `import-x` has this.
    check_self_reference: Option<bool>,
    /// Paths to check or to leave alone whatever the other options say.
    path_group_overrides: Option<Vec<PathGroupOverride>>,
    /// Fix the imports, and do not only suggest it. Only `import-x` has this.
    fix: Option<bool>,
    /// Settings by extension can also stand here, without `pattern`.
    #[serde(flatten)]
    extensions: FxHashMap<String, Value>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PathGroupOverride {
    /// Glob pattern of import paths.
    pattern: String,
    /// Options of `minimatch`.
    #[serde(default)]
    pattern_options: Option<PatternOptions>,
    action: Action,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Action {
    Enforce,
    Ignore,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires or disallows the extension of the file in an import path.
    ///
    /// ### Why is this bad?
    ///
    /// Node.js and browsers need the extension, and most bundlers do not. A project that mixes the
    /// two forms may fail in one of them.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import a from "./a.js";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import a from "./a";
    /// ```
    Extensions,
    import,
    restriction,
    fix_suggestion,
    config = Config,
    version = "1.100.0",
    short_description = "Require or disallow file extensions in import paths.",
);

impl Rule for Extensions {
    fn from_configuration(value: Value) -> Result<Self, serde_json::Error> {
        ExtensionsRule::new(value, Original::Import).map(|rule| Self(Box::new(rule)))
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::Import);
    }
}

/// The body of the rule. `rules/import_x/extensions.rs` runs it too.
#[derive(Debug, Default, Clone)]
pub struct ExtensionsRule {
    default: Modifier,
    by_extension: FxHashMap<String, Modifier>,
    ignores_packages: bool,
    checks_types: bool,
    checks_own_package: bool,
    overrides: Vec<(Minimatch, Action)>,
    has_fix: bool,
}

/// An import path in its parts.
struct ImportPath<'a> {
    /// The path without what follows `?` or `#`.
    path: &'a str,
    /// `?` or `#` and the text after it.
    rest: &'a str,
}

/// What an import has to look like.
struct Change {
    path: String,
    message: String,
}

impl ExtensionsRule {
    /// # Errors
    /// Returns an error for options of the wrong type.
    pub fn new(value: Value, original: Original) -> Result<Self, serde_json::Error> {
        let mut rule = Self::default();
        let items = serde_json::from_value::<Option<Vec<Config>>>(value)?;
        for item in items.into_iter().flatten() {
            match item {
                Config::Modifier(modifier) => rule.default = modifier,
                Config::Options(options) => rule.add(*options, original),
                Config::Extensions(modifiers) => {
                    // The original takes any value of `fix` for the option as well
                    rule.has_fix |= original == Original::ImportX && modifiers.contains_key("fix");
                    rule.by_extension.extend(modifiers);
                }
            }
        }
        if rule.default == Modifier::IgnorePackages {
            rule.default = Modifier::Always;
            rule.ignores_packages = true;
        }
        Ok(rule)
    }

    fn add(&mut self, options: Options, original: Original) {
        let is_import_x = original == Original::ImportX;
        self.has_fix = options.fix.unwrap_or(self.has_fix);
        let has_options = options.pattern.is_some()
            || options.ignore_packages.is_some()
            || options.check_type_imports.is_some()
            || (is_import_x
                && (options.check_self_reference.is_some()
                    || options.path_group_overrides.is_some()));
        if !has_options {
            // All keys are extensions then
            for (extension, modifier) in options.extensions {
                if let Ok(modifier) = serde_json::from_value(modifier) {
                    self.by_extension.insert(extension, modifier);
                }
            }
            return;
        }
        self.by_extension.extend(options.pattern.into_iter().flatten());
        self.ignores_packages = options.ignore_packages.unwrap_or(self.ignores_packages);
        self.checks_types = options.check_type_imports.unwrap_or(self.checks_types);
        self.checks_own_package = options.check_self_reference.unwrap_or(self.checks_own_package);
        for group in options.path_group_overrides.into_iter().flatten() {
            let glob_options = group.pattern_options.map_or_else(
                || GlobOptions { nocomment: true, ..GlobOptions::default() },
                GlobOptions::from,
            );
            self.overrides.push((original.glob(&group.pattern, glob_options), group.action));
        }
    }

    fn modifier_of(&self, extension: &str) -> Modifier {
        self.by_extension.get(extension).copied().unwrap_or(self.default)
    }

    fn is_required(&self, extension: &str, is_package: bool) -> bool {
        self.modifier_of(extension) == Modifier::Always && !(self.ignores_packages && is_package)
    }

    fn is_forbidden(&self, extension: &str) -> bool {
        self.modifier_of(extension) == Modifier::Never
    }

    pub fn run(&self, ctx: &LintContext, original: Original) {
        let imports = ImportContext::new(ctx, original);
        let options = ModuleOptions { commonjs: true, ..ModuleOptions::default() };
        let Ok(filter) = RequestFilter::new(&options) else { return };
        for request in imports.requests() {
            let specifier = request.specifier;
            if specifier.is_empty() || !filter.includes(request, original) {
                continue;
            }
            let action = self
                .overrides
                .iter()
                .find(|(glob, _)| glob.matches(specifier))
                .map(|(_, action)| *action);
            if action == Some(Action::Ignore) {
                continue;
            }
            let is_enforced = action.is_some();
            if !is_enforced && is_built_in(specifier, imports.settings, &Resolved::NotFound) {
                continue;
            }
            match original {
                Original::Import => self.check_import(request, is_enforced, &imports),
                Original::ImportX => self.check_import_x(request, is_enforced, &imports),
            }
        }
    }

    fn check_import(&self, request: &Request, is_enforced: bool, imports: &ImportContext) {
        let specifier = request.specifier;
        let path = without_query(specifier);
        if !is_enforced && is_only_package(path) {
            return;
        }
        let resolved = imports.resolve(path);
        let extension = extension_of(resolved.path().unwrap_or(path));
        let ends_with_it = has_extension(path, extension);
        let is_package = || imports.is_external_module(path, &resolved) || is_scoped(path);
        if ends_with_it {
            if self.is_forbidden(extension) && works_without(path, &resolved, imports) {
                report_unexpected(request, extension, vec![], self.has_fix, imports);
            }
        } else if (self.checks_types || !request.is_type)
            && self.is_required(extension, !is_enforced && is_package())
        {
            let shown =
                if extension.is_empty() { String::new() } else { format!("\"{extension}\" ") };
            imports.ctx.diagnostic(
                OxcDiagnostic::warn(format!("Missing file extension {shown}for \"{specifier}\""))
                    .with_label(request.source),
            );
        }
    }

    fn check_import_x(&self, request: &Request, is_enforced: bool, imports: &ImportContext) {
        let ImportPath { path, rest } = split_path(request.specifier);
        if !is_enforced && is_only_package(path) {
            return;
        }
        let resolved = imports.resolve(path);
        let is_declaration = resolved.path().is_some_and(is_declaration_file);
        let extension = extension_of(match resolved.path() {
            // `./a.js` can stand for `./a.ts`
            Some(real) if !is_declaration && !is_other_extension(path, real) => real,
            _ => path,
        });
        if !self.checks_types && is_type_only(request, imports.ctx, Original::ImportX) {
            return;
        }
        let is_package = imports.is_external_module(path, &resolved)
            || is_scoped(path)
            || (self.checks_own_package && is_own_package(path, imports));
        if has_extension(path, extension) {
            if self.is_forbidden(extension) && works_without(path, &resolved, imports) {
                let changes = remove_extension(request, path, rest, extension, &resolved, imports);
                report_unexpected(request, extension, changes, self.has_fix, imports);
            }
            return;
        }
        if is_declaration && extension.is_empty() && is_package {
            return;
        }
        let is_package = !is_enforced && is_package;
        let candidates = if (!extension.is_empty() && self.is_forbidden(extension))
            || !extname(path).is_empty()
        {
            vec![]
        } else {
            self.candidates(path, &resolved, is_package, imports)
        };
        let extension = match candidates.as_slice() {
            // The file can have more than one extension, so the import has to say which
            [_, _, ..] => {
                self.report_missing(request, "", None, imports);
                return;
            }
            [candidate] => *candidate,
            [] => extension,
        };
        if let Some(real) = resolved.path()
            && extension.is_empty()
            && !(is_declaration
                && ["js", "jsx", "mjs", "cjs"].iter().any(|it| has_runtime_file(real, it, imports)))
        {
            return;
        }
        if self.is_required(extension, is_package) {
            let change = add_extension(path, extension, &resolved, imports).map(|fixed| {
                let path = format!("{fixed}{rest}");
                let message = format!(
                    "Add \"{extension}\" file extension from \"{}\" into \"{path}\"",
                    request.specifier
                );
                Change { path, message }
            });
            self.report_missing(request, extension, change, imports);
        }
    }

    /// Required extensions that lead to the same file as the import.
    fn candidates<'s>(
        &'s self,
        path: &str,
        resolved: &Resolved,
        is_package: bool,
        imports: &ImportContext,
    ) -> Vec<&'s str> {
        let candidates = self.by_extension.keys().map(String::as_str);
        candidates
            .filter(|candidate| self.is_required(candidate, is_package))
            .filter(|candidate| {
                let longer = append(path, candidate);
                let with_it = imports.resolve(&longer);
                let Some(found) = with_it.path() else { return false };
                match resolved.path() {
                    Some(real) => found == real && has_runtime_file(real, candidate, imports),
                    None => {
                        basename(found).ends_with(&format!(".{candidate}"))
                            || is_other_extension(&longer, found)
                    }
                }
            })
            .collect()
    }

    fn report_missing(
        &self,
        request: &Request,
        extension: &str,
        change: Option<Change>,
        imports: &ImportContext,
    ) {
        let specifier = request.specifier;
        let message = if extension.is_empty() {
            format!(
                "Missing file extension for \"{specifier}\", but it cannot be determined automatically. Add the extension manually or configure an import resolver."
            )
        } else {
            format!("Missing file extension \"{extension}\" for \"{specifier}\"")
        };
        report(message, request, change.into_iter().collect(), self.has_fix, imports);
    }
}

fn report_unexpected(
    request: &Request,
    extension: &str,
    changes: Vec<Change>,
    has_fix: bool,
    imports: &ImportContext,
) {
    let specifier = request.specifier;
    let message = format!("Unexpected use of file extension \"{extension}\" for \"{specifier}\"");
    report(message, request, changes, has_fix, imports);
}

/// Reports an import. The first change can be the fix, or all of them are suggestions.
fn report(
    message: String,
    request: &Request,
    changes: Vec<Change>,
    has_fix: bool,
    imports: &ImportContext,
) {
    let ctx = imports.ctx;
    let diagnostic = OxcDiagnostic::warn(message).with_label(request.source);
    let source = request.source.source_text(ctx.source_text());
    // A text that goes on in the next line stays as it is
    let is_simple = source.len() > 2 && !source.contains(['\n', '\r', '\u{2028}', '\u{2029}']);
    let quote = &source[..1];
    let text = |path: &str| {
        if is_simple { format!("{quote}{path}{quote}") } else { source.to_string() }
    };
    match changes.first() {
        None => ctx.diagnostic(diagnostic),
        Some(change) if has_fix => {
            ctx.diagnostic_with_fix(diagnostic, |fixer| {
                fixer.replace(request.source, text(&change.path))
            });
        }
        Some(_) => {
            let fixer = RuleFixer::new(crate::fixer::FixKind::Suggestion, ctx);
            ctx.diagnostic_with_suggestions(
                diagnostic,
                changes.into_iter().map(|change| {
                    fixer.replace(request.source, text(&change.path)).with_message(change.message)
                }),
            );
        }
    }
}

/// The path without `?` and the text after it.
fn without_query(specifier: &str) -> &str {
    let is_on_line = |rest: &str| !rest.contains(['\n', '\r', '\u{2028}', '\u{2029}']);
    specifier
        .match_indices('?')
        .find(|(at, _)| is_on_line(&specifier[*at..]))
        .map_or(specifier, |(at, _)| &specifier[..at])
}

fn split_path(specifier: &str) -> ImportPath<'_> {
    // A `#` at the start is a name from `imports` in `package.json`
    let hash = specifier.find('#').filter(|at| *at > 0);
    let at = specifier.find('?').into_iter().chain(hash).min().unwrap_or(specifier.len());
    let (path, rest) = specifier.split_at(at);
    ImportPath { path, rest }
}

/// The extension without its dot.
fn extension_of(path: &str) -> &str {
    extname(path).strip_prefix('.').unwrap_or_default()
}

fn has_extension(path: &str, extension: &str) -> bool {
    !extension.is_empty()
        && path.strip_suffix(extension).is_some_and(|before| before.ends_with('.'))
}

/// Whether the path is the name of a package without a file in it.
fn is_only_package(path: &str) -> bool {
    let slashes = path.matches('/').count();
    !matches!(path, "." | "..") && (slashes == 0 || (is_scoped(path) && slashes <= 1))
}

fn is_own_package(path: &str, imports: &ImportContext) -> bool {
    path.starts_with(|char: char| char.is_ascii_alphanumeric() || char == '_')
        && imports
            .settings
            .named_package_of(imports.path())
            .is_some_and(|(name, _)| path.split('/').next() == Some(name.as_str()))
}

/// Whether the import leads to the same file without its extension.
fn works_without(path: &str, resolved: &Resolved, imports: &ImportContext) -> bool {
    imports.resolve(&path[..path.len() - extname(path).len()]) == *resolved
}

fn is_declaration_file(path: &str) -> bool {
    [".d.ts", ".d.cts", ".d.mts"].iter().any(|extension| path.ends_with(extension))
}

/// Whether the import and the file have the same name with two extensions.
fn is_other_extension(path: &str, real: &str) -> bool {
    let (named, found) = (extname(path), extname(real));
    !named.is_empty()
        && !found.is_empty()
        && named != found
        && stem(path, named) == stem(real, found)
}

/// `path.basename(path, extension)`
fn stem<'p>(path: &'p str, extension: &str) -> &'p str {
    let name = basename(path);
    name.strip_suffix(extension).filter(|stem| !stem.is_empty()).unwrap_or(name)
}

/// Whether a file with the extension stands next to a `.d.ts` file.
fn has_runtime_file(real: &str, extension: &str, imports: &ImportContext) -> bool {
    let Some(stem) = [".d.ts", ".d.cts", ".d.mts"].iter().find_map(|it| real.strip_suffix(it))
    else {
        return true;
    };
    imports.settings.exists(&format!("{stem}.{extension}"))
}

fn append(path: &str, extension: &str) -> String {
    if path.ends_with(['/', '\\', '.']) {
        index_of(path, extension)
    } else {
        format!("{path}.{extension}")
    }
}

/// `./a/index.js` for the folder `./a`.
fn index_of(path: &str, extension: &str) -> String {
    format!("{}/index.{extension}", path.strip_suffix('/').unwrap_or(path))
}

/// The path with its extension, or `None` if that would lead to another file.
fn add_extension(
    path: &str,
    extension: &str,
    resolved: &Resolved,
    imports: &ImportContext,
) -> Option<String> {
    if extension.is_empty() {
        return None;
    }
    let longer = append(path, extension);
    let Some(real) = resolved.path() else { return Some(longer) };
    let index = index_of(path, extension);
    if stem(real, &format!(".{extension}")) == "index" && imports.resolve(&index) == *resolved {
        return Some(index);
    }
    (imports.resolve(&longer) == *resolved).then_some(longer)
}

/// The paths without the extension, and without `/index` if the folder leads to the same file.
fn remove_extension(
    request: &Request,
    path: &str,
    rest: &str,
    extension: &str,
    resolved: &Resolved,
    imports: &ImportContext,
) -> Vec<Change> {
    let shorter = &path[..path.len() - extension.len() - 1];
    let folder =
        shorter.strip_suffix("/index").filter(|folder| imports.resolve(folder) == *resolved);
    folder
        .into_iter()
        .chain([shorter])
        .map(|path| {
            let path = format!("{path}{rest}");
            let message = format!(
                "Remove unexpected \"{extension}\" file extension from \"{}\" into \"{path}\"",
                request.specifier
            );
            Change { path, message }
        })
        .collect()
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<Extensions>();
}
