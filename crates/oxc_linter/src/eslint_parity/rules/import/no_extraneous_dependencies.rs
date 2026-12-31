use std::sync::{Arc, OnceLock};

use cow_utils::CowUtils;
use indexmap::IndexSet;
use rustc_hash::{FxBuildHasher, FxHashSet};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;

use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        import::Original,
        import_file::{ImportContext, read_json},
        import_requests::{Request, RequestFilter, is_type_only},
        import_type::ImportType,
        json_error::describe_json_error,
        minimatch::{GlobOptions, Minimatch},
        node_path::{join, resolve},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoExtraneousDependencies(Box<ExtraneousDependenciesRule>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    /// `false` reports imports of packages in `devDependencies`. A list of glob patterns names the
    /// files that may import them.
    dev_dependencies: Option<FlagOrGlobs>,
    /// The same for `optionalDependencies`.
    optional_dependencies: Option<FlagOrGlobs>,
    /// The same for `peerDependencies`.
    peer_dependencies: Option<FlagOrGlobs>,
    /// The same for `bundledDependencies`.
    bundled_dependencies: Option<FlagOrGlobs>,
    /// Folders with the `package.json` to use, instead of the closest one.
    package_dir: Option<TextOrList>,
    /// Check imports that count as internal.
    include_internal: bool,
    /// Check `import type`.
    include_types: bool,
    /// Packages to leave alone. Only `import-x` has this.
    whitelist: Vec<String>,
    /// Packages that another package brings along. Only `import-x` has this.
    #[schemars(with = "std::collections::BTreeMap<String, Vec<String>>")]
    transitive_dependencies: serde_json::Map<String, Value>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
enum FlagOrGlobs {
    Flag(bool),
    Globs(Vec<String>),
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
enum TextOrList {
    Text(String),
    List(Vec<String>),
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports an import of a package that `package.json` does not list.
    ///
    /// ### Why is this bad?
    ///
    /// Such a package is only there because another one needs it. It can vanish or change its version
    /// with the next install.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule, if `package.json` does not list `lodash`:
    /// ```js
    /// import _ from "lodash";
    /// ```
    ///
    /// Examples of **correct** code for this rule, if `package.json` lists `react`:
    /// ```js
    /// import React from "react";
    /// ```
    NoExtraneousDependencies,
    import,
    restriction,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow imports of packages that `package.json` does not list.",
);

impl Rule for NoExtraneousDependencies {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        ExtraneousDependenciesRule::new(value).map(|rule| Self(Box::new(rule)))
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::Import);
    }
}

/// The body of the rule. `rules/import_x/no_extraneous_dependencies.rs` runs it too.
#[derive(Debug, Default, Clone)]
pub struct ExtraneousDependenciesRule {
    config: Config,
    /// Patterns of files that may use each kind of dependency, built for the first file.
    globs: Arc<OnceLock<[Option<Vec<Minimatch>>; 4]>>,
}

/// The kinds of dependencies that can be allowed or not, in the order of `Globs`.
const KINDS: [&str; 4] =
    ["devDependencies", "optionalDependencies", "peerDependencies", "bundledDependencies"];
const DEV: usize = 0;
const OPTIONAL: usize = 1;

/// Packages that the relevant `package.json` files list.
#[derive(Debug, Default)]
struct Dependencies {
    regular: FxHashSet<String>,
    /// By `KINDS`.
    others: [IndexSet<String, FxBuildHasher>; 4],
}

/// Which lists have a package.
#[derive(Debug, Default, Clone, Copy)]
struct Declared {
    regular: bool,
    others: [bool; 4],
}

impl Declared {
    fn is_allowed(self, allowed: [bool; 4]) -> bool {
        self.regular
            || self.others.iter().zip(allowed).any(|(is_listed, allowed)| *is_listed && allowed)
    }
}

/// What the closest `package.json` says about itself.
struct OwnPackage {
    name: Option<String>,
    has_exports: bool,
}

const NOT_FOUND: &str = "The package.json file could not be found.";

impl ExtraneousDependenciesRule {
    /// # Errors
    /// Returns an error for options of the wrong type.
    pub fn new(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let config = serde_json::from_value::<DefaultRuleConfig<Config>>(value)?.into_inner();
        Ok(Self { config, globs: Arc::default() })
    }

    /// Tells for each of `KINDS` whether the linted file may import such a package.
    fn allowed_for(&self, imports: &ImportContext<'_, '_>) -> [bool; 4] {
        let config = &self.config;
        let options = [
            &config.dev_dependencies,
            &config.optional_dependencies,
            &config.peer_dependencies,
            &config.bundled_dependencies,
        ];
        let globs = self.globs.get_or_init(|| {
            let cwd = &imports.settings.cwd;
            options.map(|option| {
                let Some(FlagOrGlobs::Globs(globs)) = option else { return None };
                let dot = imports.original == Original::ImportX;
                let options = GlobOptions { dot, ..GlobOptions::default() };
                let glob = |pattern: &str| imports.original.glob(pattern, options);
                Some(
                    globs
                        .iter()
                        .flat_map(|pattern| {
                            let from_cwd = if dot {
                                resolve(cwd, pattern).cow_replace('\\', "/").into_owned()
                            } else {
                                join(cwd, pattern)
                            };
                            [glob(pattern), glob(&from_cwd)]
                        })
                        .collect(),
                )
            })
        });
        std::array::from_fn(|kind| match (&globs[kind], options[kind]) {
            (Some(globs), _) => globs.iter().any(|glob| glob.matches(imports.path())),
            (None, Some(FlagOrGlobs::Flag(is_allowed))) => *is_allowed,
            _ => true,
        })
    }

    /// Reads the lists of all relevant `package.json` files.
    fn dependencies(&self, closest: Option<&str>, imports: &ImportContext<'_, '_>) -> Dependencies {
        let mut dependencies = Dependencies::default();
        let folders = match &self.config.package_dir {
            Some(TextOrList::Text(folder)) if !folder.is_empty() => std::slice::from_ref(folder),
            Some(TextOrList::List(folders)) => folders.as_slice(),
            _ => &[],
        };
        // Only `eslint-plugin-import-x` reads the closest file next to those of `packageDir`
        if (folders.is_empty() || imports.original == Original::ImportX)
            && let Some(package) = closest.and_then(read_json)
            && let Ok(package) = package.as_ref()
        {
            dependencies.add(package, imports.original);
        }
        for folder in folders {
            let path = join(&resolve(&imports.settings.cwd, folder), "package.json");
            let problem = match read_json(&path).as_deref() {
                Some(Ok(package)) => {
                    dependencies.add(package, imports.original);
                    continue;
                }
                None => NOT_FOUND.to_string(),
                Some(Err(text)) => format!(
                    "The package.json file could not be parsed: {}",
                    describe_json_error(text).unwrap_or_default()
                ),
            };
            // With several folders, a missing file is no problem
            if folders.len() == 1 {
                let diagnostic = OxcDiagnostic::warn(problem).with_label(Span::empty(0));
                imports.ctx.diagnostic_on_line_zero(diagnostic);
                return Dependencies::default();
            }
        }
        dependencies
    }

    pub fn run(&self, ctx: &LintContext<'_>, original: Original) {
        let imports = ImportContext::new(ctx, original);
        let closest = imports.settings.find_package_json(imports.path());
        let dependencies = self.dependencies(closest.as_deref(), &imports);
        let own = closest.as_deref().and_then(read_json).and_then(|package| {
            let package = package.as_ref().as_ref().ok()?;
            Some(OwnPackage {
                name: package.get("name").and_then(Value::as_str).map(ToString::to_string),
                has_exports: package.get("exports").is_some_and(|exports| !exports.is_null()),
            })
        });
        let has_package_dir = match &self.config.package_dir {
            Some(TextOrList::Text(folder)) => !folder.is_empty(),
            Some(TextOrList::List(folders)) => !folders.is_empty(),
            None => false,
        };
        if original == Original::ImportX && closest.is_none() && !has_package_dir {
            return;
        }
        let allowed = self.allowed_for(&imports);
        let filter = RequestFilter { commonjs: true, esmodule: true, ..RequestFilter::default() };
        for request in imports.requests() {
            if !filter.includes(request, original) {
                continue;
            }
            let problem = match original {
                Original::Import => self.check_import(request, &dependencies, allowed, &imports),
                Original::ImportX => {
                    self.check_import_x(request, &dependencies, allowed, own.as_ref(), &imports)
                }
            };
            if let Some(problem) = problem {
                ctx.diagnostic(OxcDiagnostic::warn(problem).with_label(request.importer));
            }
        }
    }

    /// Whether the type of the import is one that the rule checks.
    fn is_checked_type(&self, specifier: &str, imports: &ImportContext<'_, '_>) -> bool {
        match imports.import_type(specifier) {
            ImportType::External => true,
            ImportType::Internal => self.config.include_internal,
            _ => false,
        }
    }

    fn check_import(
        &self,
        request: &Request<'_>,
        dependencies: &Dependencies,
        allowed: [bool; 4],
        imports: &ImportContext<'_, '_>,
    ) -> Option<String> {
        let is_type = is_type_only(request, imports.ctx, Original::Import);
        if (is_type && !self.config.include_types)
            || !self.is_checked_type(request.specifier, imports)
        {
            return None;
        }
        let resolved = imports.resolve(request.specifier);
        let file = resolved.path().filter(|path| !path.is_empty())?;
        let name = package_name_in(request.specifier);
        let mut declared = dependencies.find(&name, Declared::default(), Original::Import);
        if declared.is_allowed(allowed) {
            return None;
        }
        // An alias can have another name than the package it leads to
        let real_name = imports.settings.named_package_of(file).map(|(name, _)| name);
        if let Some(real_name) = real_name.as_ref().filter(|real_name| **real_name != name) {
            declared = dependencies.find(real_name, declared, Original::Import);
            if declared.is_allowed(allowed) {
                return None;
            }
        }
        Some(describe(declared, allowed, &real_name.unwrap_or(name), "npm i -S"))
    }

    fn check_import_x(
        &self,
        request: &Request<'_>,
        dependencies: &Dependencies,
        allowed: [bool; 4],
        own: Option<&OwnPackage>,
        imports: &ImportContext<'_, '_>,
    ) -> Option<String> {
        let is_type = is_type_only(request, imports.ctx, Original::ImportX);
        if (is_type && !self.config.include_types)
            || !self.is_checked_type(request.specifier, imports)
        {
            return None;
        }
        let find = |name: &str, known: Declared| dependencies.find(name, known, Original::ImportX);
        let is_listed = |name: &str| self.config.whitelist.iter().any(|other| other == name);
        let name = package_name_in(request.specifier);
        let resolved = imports.resolve(request.specifier);
        let file = resolved.path().filter(|path| !path.is_empty());
        let real_name =
            file.and_then(|file| imports.settings.named_package_of(file)).map(|it| it.0);
        // A package can import itself without an entry in `node_modules`
        if let Some(own) = own
            && own.name.as_deref() == Some(&name)
            && (file.is_none() || real_name.as_deref() == Some(&name))
        {
            return (!own.has_exports && !is_listed(&name)).then(|| {
                format!("'{name}' may only import itself if the exports field is defined in package.json")
            });
        }
        file?;
        let mut declared = find(&name, Declared::default());
        if declared.is_allowed(allowed) {
            return None;
        }

        let is_declaration_file = [".d.ts", ".d.cts", ".d.mts"]
            .iter()
            .any(|extension| imports.path().ends_with(extension));
        // `@types/babel__core` holds the types of `@babel/core`
        let runtime_name = real_name
            .as_deref()
            .and_then(|name| name.strip_prefix("@types/"))
            .filter(|_| !is_type || is_declaration_file)
            .map(|name| match name.split_once("__") {
                Some((scope, name)) => format!("@{scope}/{name}"),
                None => name.to_string(),
            });
        let shown_name = match &runtime_name {
            Some(runtime_name) if !is_declaration_file => runtime_name.clone(),
            _ => real_name.clone().unwrap_or_else(|| name.clone()),
        };
        if real_name.as_ref().is_some_and(|real_name| *real_name != name) {
            declared = find(&shown_name, declared);
            if declared.is_allowed(allowed) {
                return None;
            }
        }
        if is_listed(real_name.as_deref().unwrap_or(&name))
            || runtime_name.as_deref().is_some_and(is_listed)
        {
            return None;
        }
        if let Some(runtime_name) = &runtime_name {
            // A file with only types can also get them from the runtime package
            if is_declaration_file
                && std::iter::once(runtime_name.as_str())
                    .chain(self.providers_of(runtime_name))
                    .any(|name| find(name, Declared::default()).is_allowed(allowed))
            {
                return None;
            }
            declared = find(&shown_name, Declared::default());
        }
        for provider in self.providers_of(&shown_name) {
            declared = find(provider, declared);
        }
        if declared.is_allowed(allowed) && self.providers_of(&shown_name).next().is_some() {
            return None;
        }
        Some(describe(declared, allowed, &shown_name, &install_command(imports)))
    }

    /// Packages that bring `name` along, by `transitiveDependencies`.
    fn providers_of<'s>(&'s self, name: &'s str) -> impl Iterator<Item = &'s str> {
        self.config.transitive_dependencies.iter().flat_map(move |(provider, packages)| {
            let packages = packages.as_array().into_iter().flatten();
            packages
                .filter(move |package| package.as_str() == Some(name))
                .map(|_| provider.as_str())
        })
    }
}

/// The package that a specifier starts with.
fn package_name_in(specifier: &str) -> String {
    let mut parts = specifier.split('/');
    let first = parts.next().unwrap_or_default();
    if first.starts_with('@') {
        // JavaScript writes a missing part as `undefined`
        format!("{first}/{}", parts.next().unwrap_or("undefined"))
    } else {
        first.to_string()
    }
}

/// The command that the message of `eslint-plugin-import-x` tells to run.
///
/// It depends on the tool that started the linter. Recorded cases name `npm`.
fn install_command(imports: &ImportContext<'_, '_>) -> String {
    let agent = if imports.settings.is_recorded_case {
        String::new()
    } else {
        std::env::var("npm_config_user_agent").unwrap_or_default()
    };
    match agent.split('/').next() {
        Some(client @ ("yarn" | "pnpm" | "bun")) => format!("{client} add"),
        Some("deno") => "deno add npm:".to_string(),
        _ => "npm i".to_string(),
    }
}

fn describe(declared: Declared, allowed: [bool; 4], name: &str, install: &str) -> String {
    let start = format!("'{name}' should be listed in the project's dependencies");
    for kind in [DEV, OPTIONAL] {
        if declared.others[kind] && !allowed[kind] {
            return format!("{start}, not {}.", KINDS[kind]);
        }
    }
    let space = if install.ends_with(':') { "" } else { " " };
    format!("{start}. Run '{install}{space}{name}' to add it")
}

/// Names that every JavaScript object has. `eslint-plugin-import` finds them in each list.
const OBJECT_MEMBERS: [&str; 12] = [
    "constructor",
    "hasOwnProperty",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toLocaleString",
    "toString",
    "valueOf",
    "__proto__",
    "__defineGetter__",
    "__defineSetter__",
    "__lookupGetter__",
    "__lookupSetter__",
];

impl Dependencies {
    /// Adds the lists of one `package.json`.
    fn add(&mut self, package: &Value, original: Original) {
        let names = |field: &str| {
            package
                .get(field)
                .and_then(Value::as_object)
                .into_iter()
                .flat_map(serde_json::Map::keys)
        };
        self.regular.extend(names("dependencies").cloned());
        for (kind, field) in KINDS.iter().enumerate().take(3) {
            self.others[kind].extend(names(field).cloned());
        }
        // An object is an older way to write this list
        let bundled = ["bundleDependencies", "bundledDependencies"].iter().find_map(|field| {
            Some(match package.get(field)? {
                Value::Array(names) => {
                    names.iter().filter_map(Value::as_str).map(ToString::to_string).collect()
                }
                Value::Object(names) => names.keys().cloned().collect::<Vec<_>>(),
                _ => return None,
            })
        });
        let bundled = bundled.unwrap_or_default();
        let known = &mut self.others[3];
        if original == Original::Import {
            // It merges the lists by position, so the later one replaces the start of the other
            let rest: Vec<String> = known.iter().skip(bundled.len()).cloned().collect();
            known.clear();
            known.extend(bundled.into_iter().chain(rest));
        } else {
            known.extend(bundled);
        }
    }

    /// Adds what the lists say about a package to `known`.
    ///
    /// `a/b/c` also counts as listed if `a/b` or `a` is, for a `package.json` inside a package.
    fn find(&self, name: &str, known: Declared, original: Original) -> Declared {
        let mut declared = known;
        let parts: Vec<&str> = name.split('/').collect();
        for (index, _) in parts.iter().enumerate().filter(|(_, part)| !part.starts_with('@')) {
            let ancestor = parts[..=index].join("/");
            let is_member =
                original == Original::Import && OBJECT_MEMBERS.contains(&ancestor.as_str());
            declared.regular |= is_member || self.regular.contains(&ancestor);
            for (kind, is_listed) in declared.others.iter_mut().enumerate() {
                *is_listed |= (is_member && kind < 3) || self.others[kind].contains(&ancestor);
            }
        }
        declared
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoExtraneousDependencies>();
}
