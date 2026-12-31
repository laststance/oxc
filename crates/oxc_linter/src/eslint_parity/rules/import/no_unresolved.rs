use schemars::JsonSchema;
use serde::Deserialize;

use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        import::Original,
        import_file::ImportContext,
        import_requests::{ModuleOptions, RequestFilter},
        import_resolve::Resolved,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoUnresolved(Box<UnresolvedRule>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    #[serde(flatten)]
    modules: ModuleOptions,
    /// Report a path whose casing differs from the file on disk. The default is `true`.
    case_sensitive: Option<bool>,
    /// Also check the casing of the folders above the one that ESLint runs in.
    case_sensitive_strict: bool,
    /// Check `import type` and `export type` too. Only `import-x` has this.
    include_types: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports an import whose path leads to no file or package.
    ///
    /// ### Why is this bad?
    ///
    /// The code fails when it loads the module.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import { value } from "./file-that-does-not-exist";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import { value } from "./file-that-exists";
    /// ```
    NoUnresolved,
    import,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Ensure imports lead to a module that exists.",
);

impl Rule for NoUnresolved {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        UnresolvedRule::new(value).map(|rule| Self(Box::new(rule)))
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::Import);
    }
}

/// The body of the rule. `rules/import_x/no_unresolved.rs` runs it too.
#[derive(Debug, Clone)]
pub struct UnresolvedRule {
    filter: RequestFilter,
    case_sensitive: bool,
    case_sensitive_strict: bool,
    include_types: bool,
}

impl Default for UnresolvedRule {
    fn default() -> Self {
        Self {
            filter: RequestFilter { esmodule: true, ..RequestFilter::default() },
            case_sensitive: true,
            case_sensitive_strict: false,
            include_types: false,
        }
    }
}

impl UnresolvedRule {
    /// # Errors
    /// Returns an error for options of the wrong type, and for a pattern that is not valid.
    pub fn new(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let config = serde_json::from_value::<DefaultRuleConfig<Config>>(value)?.into_inner();
        Ok(Self {
            filter: RequestFilter::new(&config.modules)?,
            case_sensitive: config.case_sensitive.unwrap_or(true),
            case_sensitive_strict: config.case_sensitive_strict,
            include_types: config.include_types,
        })
    }

    pub fn run(&self, ctx: &LintContext<'_>, original: Original) {
        let imports = ImportContext::new(ctx, original);
        let includes_types = self.include_types && original == Original::ImportX;
        for request in imports.requests() {
            if !self.filter.includes(request, original) || (request.is_type && !includes_types) {
                continue;
            }
            let specifier = request.specifier;
            let problem = match imports.resolve(specifier) {
                Resolved::NotFound => format!("Unable to resolve path to module '{specifier}'."),
                Resolved::Path(path)
                    if (self.case_sensitive || self.case_sensitive_strict)
                        && !imports.settings.has_right_casing(
                            &path,
                            self.case_sensitive_strict,
                            original,
                        ) =>
                {
                    format!("Casing of {specifier} does not match the underlying filesystem.")
                }
                _ => continue,
            };
            ctx.diagnostic(OxcDiagnostic::warn(problem).with_label(request.source));
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnresolved>();
}
