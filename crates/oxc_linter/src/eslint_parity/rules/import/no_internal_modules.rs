use cow_utils::CowUtils;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        ecma_regex::EcmaRegex,
        import::Original,
        import_file::ImportContext,
        import_requests::RequestFilter,
        import_type::ImportType,
        minimatch::{GlobOptions, Minimatch},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoInternalModules(Box<InternalModulesRule>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Config {
    /// Glob patterns of modules that code may reach into.
    allow: Vec<String>,
    /// Glob patterns of modules that code must not import. `allow` has no meaning next to it.
    forbid: Option<Vec<String>>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports an import of a file inside a folder or package, such as `./actions/get-user`.
    ///
    /// ### Why is this bad?
    ///
    /// A folder with an index file says there what it offers. Code that imports the other files
    /// breaks when they move.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import { getUser } from "./actions/get-user";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import { getUser } from "./actions";
    /// ```
    NoInternalModules,
    import,
    restriction,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow imports of files inside other modules.",
);

impl Rule for NoInternalModules {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        InternalModulesRule::new(value, Original::Import).map(|rule| Self(Box::new(rule)))
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::Import);
    }
}

/// The body of the rule. `rules/import_x/no_internal_modules.rs` runs it too.
#[derive(Debug, Default, Clone)]
pub struct InternalModulesRule {
    patterns: Vec<Pattern>,
    /// `patterns` come from `forbid`, not from `allow`.
    forbids: bool,
}

#[derive(Debug, Clone)]
enum Pattern {
    /// `minimatch.makeRe(pattern)`, which `eslint-plugin-import` tests.
    Regex(EcmaRegex),
    /// A pattern, and the folders of its parts that end in `/**`. `lodash/**` also means `lodash`.
    Glob(Minimatch, Vec<Minimatch>),
}

impl Pattern {
    fn new(pattern: &str, original: Original) -> Option<Self> {
        if original == Original::Import {
            let regex = original.glob(pattern, GlobOptions::default()).make_re();
            return regex.map(Self::Regex);
        }
        if pattern.is_empty() {
            return None;
        }
        let options = GlobOptions { dot: true, ..GlobOptions::default() };
        let glob = original.glob(pattern, options);
        let folders = glob.glob_set.iter().filter_map(|glob| {
            let folder = glob.strip_suffix("/**")?;
            let folder = folder.trim_end_matches("/**");
            let options = GlobOptions {
                dot: true,
                nocomment: true,
                nonegate: true,
                ..GlobOptions::default()
            };
            Some(original.glob(folder, options))
        });
        let folders = folders.collect();
        Some(Self::Glob(glob, folders))
    }

    fn matches(&self, path: &str) -> bool {
        match self {
            Self::Regex(regex) => regex.is_match(path),
            Self::Glob(glob, folders) => {
                let is_folder = || folders.iter().any(|folder| folder.matches(path));
                if glob.negate {
                    !path.is_empty() && glob.matches(path) && !is_folder()
                } else {
                    glob.matches(path) || is_folder()
                }
            }
        }
    }
}

/// Splits a specifier at slashes, without `.` and with each `..` resolved.
fn steps_of(specifier: &str) -> Vec<&str> {
    let mut steps = vec![];
    for step in specifier.split(['/', '\\']) {
        match step {
            "" | "." => {}
            ".." => {
                steps.pop();
            }
            step => steps.push(step),
        }
    }
    steps
}

impl InternalModulesRule {
    /// # Errors
    /// Returns an error for options of the wrong type.
    pub fn new(value: serde_json::Value, original: Original) -> Result<Self, serde_json::Error> {
        let config = serde_json::from_value::<DefaultRuleConfig<Config>>(value)?.into_inner();
        let forbids = config.forbid.is_some();
        let patterns = config.forbid.unwrap_or(config.allow);
        Ok(Self {
            patterns: patterns.iter().filter_map(|it| Pattern::new(it, original)).collect(),
            forbids,
        })
    }

    fn matches(&self, path: &str) -> bool {
        self.patterns.iter().any(|pattern| pattern.matches(path))
    }

    pub fn run(&self, ctx: &LintContext<'_>, original: Original) {
        let imports = ImportContext::new(ctx, original);
        let filter = RequestFilter { commonjs: true, esmodule: true, ..RequestFilter::default() };
        for request in imports.requests() {
            let specifier = request.specifier;
            if filter.includes(request, original)
                && matches!(
                    imports.import_type(specifier),
                    ImportType::Parent
                        | ImportType::Index
                        | ImportType::Sibling
                        | ImportType::External
                        | ImportType::Internal
                )
                && self.is_violation(specifier, &imports)
            {
                ctx.diagnostic(
                    OxcDiagnostic::warn(format!("Reaching to \"{specifier}\" is not allowed."))
                        .with_label(request.source),
                );
            }
        }
    }

    fn is_violation(&self, specifier: &str, imports: &ImportContext<'_, '_>) -> bool {
        let steps = steps_of(specifier);
        // A scope such as `@org` is no folder
        if !self.forbids && steps.iter().filter(|step| !step.starts_with('@')).count() <= 1 {
            return false;
        }
        let path = steps.join("/");
        if self.matches(&path) || self.matches(&format!("/{path}")) {
            return self.forbids;
        }
        // The pattern can also mean the file that the import leads to
        imports
            .resolve(specifier)
            .path()
            .is_some_and(|file| self.matches(&file.cow_replace('\\', "/")) == self.forbids)
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoInternalModules>();
}
