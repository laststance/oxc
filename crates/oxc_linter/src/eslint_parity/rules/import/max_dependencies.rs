use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        import::Original,
        import_file::ImportContext,
        import_requests::{ModuleOptions, RequestFilter, RequestKind, is_type_only},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct MaxDependencies(Box<DependenciesRule>);

/// The body of the rule. `rules/import_x/max_dependencies.rs` runs it too.
#[derive(Debug, Default, Clone)]
pub struct DependenciesRule(Option<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    /// Number of modules that a file may import. The default is 10.
    max: Option<f64>,
    /// Do not count `import type`.
    ignore_type_imports: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Limits how many modules a file imports.
    ///
    /// ### Why is this bad?
    ///
    /// A file with many imports often does several things at once, and is hard to test.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule with `{ "max": 1 }`:
    /// ```js
    /// import a from "a";
    /// import b from "b";
    /// ```
    ///
    /// Examples of **correct** code for this rule with `{ "max": 1 }`:
    /// ```js
    /// import a from "a";
    /// ```
    MaxDependencies,
    import,
    pedantic,
    config = Config,
    version = "1.100.0",
    short_description = "Limit the number of modules that a file imports.",
);

impl Rule for MaxDependencies {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        DependenciesRule::new(value).map(|rule| Self(Box::new(rule)))
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::Import);
    }
}

impl DependenciesRule {
    /// # Errors
    /// Returns an error for options of the wrong type.
    pub fn new(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let options = serde_json::from_value::<Option<Vec<Config>>>(value)?;
        Ok(Self(options.and_then(|options| options.into_iter().next())))
    }

    pub fn run(&self, ctx: &LintContext, original: Original) {
        let is_import_x = original == Original::ImportX;
        let max = match &self.0 {
            // One original has no limit at all if the options leave it out
            Some(Config { max: None, .. }) if !is_import_x => return,
            Some(Config { max: Some(max), .. }) => *max,
            _ => 10.0,
        };
        let ignores_types = self.0.as_ref().is_some_and(|config| config.ignore_type_imports);
        let options = ModuleOptions { commonjs: true, ..ModuleOptions::default() };
        let Ok(filter) = RequestFilter::new(&options) else { return };
        let mut names = FxHashSet::default();
        let mut last = ctx.nodes().program().span;
        for request in ImportContext::new(ctx, original).requests() {
            if !filter.includes(request, original) {
                continue;
            }
            let is_type = if is_import_x {
                is_type_only(request, ctx, original)
            } else {
                request.is_type && request.kind == RequestKind::Import
            };
            let is_counted = !ignores_types || !is_type;
            if is_counted {
                names.insert(request.specifier);
            }
            if is_counted || !is_import_x {
                last = request.source;
            }
        }
        #[expect(clippy::cast_precision_loss, reason = "no file has that many imports")]
        if names.len() as f64 > max {
            let message = format!("Maximum number of dependencies ({max}) exceeded.");
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(last));
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<MaxDependencies>();
}
