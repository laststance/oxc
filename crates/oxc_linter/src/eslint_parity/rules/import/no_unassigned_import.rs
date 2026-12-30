use cow_utils::CowUtils;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        import::Original,
        import_file::ImportContext,
        import_statements::static_require,
        minimatch::GlobOptions,
        node_path::{dirname, join, resolve},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoUnassignedImport(Box<UnassignedImportRule>);

/// The body of the rule. `rules/import_x/no_unassigned_import.rs` runs it too.
#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct UnassignedImportRule {
    /// Glob patterns of modules to allow, such as `**/*.css`.
    allow: Vec<String>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports `import "a"`, and `require("a")` on its own.
    ///
    /// ### Why is this bad?
    ///
    /// Such an import only runs the module for what it changes elsewhere. A reader cannot see what
    /// that is.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import "a";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import a from "a";
    /// ```
    NoUnassignedImport,
    import,
    suspicious,
    config = UnassignedImportRule,
    version = "1.100.0",
    short_description = "Disallow imports that take nothing from the module.",
);

impl Rule for NoUnassignedImport {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        UnassignedImportRule::new(value).map(|rule| Self(Box::new(rule)))
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::Import);
    }
}

impl UnassignedImportRule {
    /// # Errors
    /// Returns an error for options of the wrong type.
    pub fn new(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    pub fn run(&self, ctx: &LintContext, original: Original) {
        let imports = ImportContext::new(ctx, original);
        for node in ctx.nodes().iter() {
            let (source, span) = match node.kind() {
                AstKind::ImportDeclaration(import)
                    if import.specifiers.iter().flatten().next().is_none() =>
                {
                    let Some(source) = import.source.value.as_str() else { continue };
                    (source, import.span)
                }
                AstKind::ExpressionStatement(statement) => {
                    let Expression::CallExpression(call) =
                        statement.expression.without_parentheses()
                    else {
                        continue;
                    };
                    let Some(source) = static_require(call) else { continue };
                    (source, call.span)
                }
                _ => continue,
            };
            if !self.is_allowed(source, &imports) {
                ctx.diagnostic(
                    OxcDiagnostic::warn("Imported module should be assigned").with_label(span),
                );
            }
        }
    }

    fn is_allowed(&self, source: &str, imports: &ImportContext) -> bool {
        if self.allow.is_empty() {
            return false;
        }
        let original = imports.original;
        let is_import_x = original == Original::ImportX;
        let path = if source.starts_with(['.', '/']) {
            resolve(dirname(imports.path()), source)
        } else {
            source.to_string()
        };
        let options =
            GlobOptions { dot: is_import_x, nocomment: is_import_x, ..GlobOptions::default() };
        let cwd = &imports.settings.cwd;
        self.allow.iter().any(|glob| {
            let full = if is_import_x {
                resolve(cwd, glob).cow_replace('\\', "/").into_owned()
            } else {
                join(cwd, glob)
            };
            original.glob(glob, options).matches(&path)
                || original.glob(&full, options).matches(&path)
        })
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnassignedImport>();
}
