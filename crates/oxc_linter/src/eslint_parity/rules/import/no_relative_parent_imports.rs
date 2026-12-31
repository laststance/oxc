use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;

use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        import::Original,
        import_file::{ImportContext, real_path},
        import_requests::{ModuleOptions, RequestFilter},
        import_type::ImportType,
        node_path::{basename, dirname, join, relative},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoRelativeParentImports(Box<ParentImportsRule>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    #[serde(flatten)]
    modules: ModuleOptions,
    /// Number of folders that an import may go up. Only `import-x` has this.
    max_levels: usize,
    /// Allow names from `imports` in `package.json`, such as `#a`. Only `import-x` has this.
    ignore_private_imports: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports an import that leads to a folder above the file.
    ///
    /// ### Why is this bad?
    ///
    /// In a project where folders only depend on what is inside of them, each folder can move or
    /// become a package of its own.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import a from "../a";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import a from "./folder/a";
    /// ```
    NoRelativeParentImports,
    import,
    restriction,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow imports from folders above the file.",
);

impl Rule for NoRelativeParentImports {
    fn from_configuration(value: Value) -> Result<Self, serde_json::Error> {
        ParentImportsRule::new(value).map(|rule| Self(Box::new(rule)))
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::Import);
    }
}

/// The body of the rule. `rules/import_x/no_relative_parent_imports.rs` runs it too.
#[derive(Debug, Clone)]
pub struct ParentImportsRule {
    filter: RequestFilter,
    most_levels: usize,
    ignores_private: bool,
}

impl Default for ParentImportsRule {
    fn default() -> Self {
        let filter = RequestFilter { esmodule: true, ..RequestFilter::default() };
        Self { filter, most_levels: 0, ignores_private: false }
    }
}

impl ParentImportsRule {
    /// # Errors
    /// Returns an error for options of the wrong type, and for a pattern that is not valid.
    pub fn new(value: Value) -> Result<Self, serde_json::Error> {
        let config = serde_json::from_value::<DefaultRuleConfig<Config>>(value)?.into_inner();
        Ok(Self {
            filter: RequestFilter::new(&config.modules)?,
            most_levels: config.max_levels,
            ignores_private: config.ignore_private_imports,
        })
    }

    pub fn run(&self, ctx: &LintContext, original: Original) {
        let imports = ImportContext::new(ctx, original);
        for request in imports.requests() {
            let name = request.specifier;
            if !self.filter.includes(request, original)
                || (self.ignores_private && is_private_import(name, &imports))
                || imports.import_type(name) == ImportType::External
            {
                continue;
            }
            let resolved = imports.resolve(name);
            let Some(path) = resolved.path() else { continue };
            let relative = relative(dirname(&file_for(path, &imports)), path);
            let levels = relative.split('/').take_while(|part| *part == "..").count();
            if imports.import_type(&relative) == ImportType::Parent
                && (original == Original::Import || levels > self.most_levels)
            {
                let file = basename(imports.path());
                ctx.diagnostic(
                    OxcDiagnostic::warn(format!(
                        "Relative imports from parent directories are not allowed. Please either pass what you're importing through at runtime (dependency injection), move `{file}` to same directory as `{name}` or consider making `{name}` a package."
                    ))
                    .with_label(request.source),
                );
            }
        }
    }
}

/// The linted file, without symbolic links if the other path is outside of the package.
fn file_for(path: &str, imports: &ImportContext) -> String {
    let file = imports.path();
    if imports.original == Original::Import
        || imports.package_path_for(path) == imports.package_path()
    {
        return file.to_string();
    }
    let real =
        || real_path(file).or_else(|| Some(join(&real_path(dirname(file))?, basename(file))));
    real().unwrap_or_else(|| file.to_string())
}

/// Whether `imports` in `package.json` offers the name.
fn is_private_import(name: &str, imports: &ImportContext) -> bool {
    if !name.starts_with('#') {
        return false;
    }
    let package = imports.settings.read_package_up(imports.path());
    let keys = package.as_ref().and_then(|(package, _)| {
        package.as_ref().as_ref().ok()?.get("imports").and_then(Value::as_object)
    });
    keys.is_some_and(|keys| {
        keys.keys().any(|key| match key.split_once('*') {
            None => key == name,
            Some((before, after)) => {
                name.starts_with(before)
                    && name != before
                    && (after.is_empty() || (name.ends_with(after) && name.len() >= key.len()))
            }
        })
    })
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoRelativeParentImports>();
}
