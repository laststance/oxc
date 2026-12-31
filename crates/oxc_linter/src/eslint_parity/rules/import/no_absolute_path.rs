use serde_json::{Value, json};

use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        import::Original,
        import_file::ImportContext,
        import_requests::{ModuleOptions, RequestFilter},
        js_text::json_text,
        node_path::{dirname, is_absolute, relative},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoAbsolutePath(Box<AbsolutePathRule>);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports an import with an absolute path, such as `/a/b.js`.
    ///
    /// ### Why is this bad?
    ///
    /// The path only exists on one computer.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import a from "/home/me/project/a.js";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import a from "./a.js";
    /// ```
    NoAbsolutePath,
    import,
    suspicious,
    fix,
    config = ModuleOptions,
    version = "1.100.0",
    short_description = "Disallow imports with an absolute path.",
);

impl Rule for NoAbsolutePath {
    fn from_configuration(value: Value) -> Result<Self, serde_json::Error> {
        AbsolutePathRule::new(value).map(|rule| Self(Box::new(rule)))
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::Import);
    }
}

/// The body of the rule. `rules/import_x/no_absolute_path.rs` runs it too.
#[derive(Debug, Clone)]
pub struct AbsolutePathRule(RequestFilter);

impl Default for AbsolutePathRule {
    fn default() -> Self {
        Self(RequestFilter { esmodule: true, commonjs: true, ..RequestFilter::default() })
    }
}

impl AbsolutePathRule {
    /// # Errors
    /// Returns an error for options of the wrong type, and for a pattern that is not valid.
    pub fn new(mut value: Value) -> Result<Self, serde_json::Error> {
        let mut options = value.get_mut(0).map_or_else(|| json!({}), Value::take);
        if let Some(options) = options.as_object_mut() {
            // Other rules only look at `require` if the options ask for it
            options.entry("commonjs").or_insert(Value::Bool(true));
        }
        RequestFilter::new(&serde_json::from_value::<ModuleOptions>(options)?).map(Self)
    }

    pub fn run(&self, ctx: &LintContext, original: Original) {
        let imports = ImportContext::new(ctx, original);
        for request in imports.requests() {
            if !is_absolute(request.specifier) || !self.0.includes(request, original) {
                continue;
            }
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn("Do not import modules using an absolute path")
                    .with_label(request.source),
                |fixer| {
                    let mut path = relative(dirname(imports.path()), request.specifier);
                    let is_relative = match original {
                        Original::Import => path.starts_with('.'),
                        // A name such as `.a` needs `./` too
                        Original::ImportX => path == ".." || path.starts_with("../"),
                    };
                    if !is_relative {
                        path.insert_str(0, "./");
                    }
                    fixer.replace(request.source, json_text(&path))
                },
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoAbsolutePath>();
}
