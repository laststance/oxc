use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_resolver::{ResolveOptions, Resolver};
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        import::{Original, declared_variable},
        import_file::ImportContext,
        minimatch::{GlobOptions, Minimatch},
        node_path::dirname,
        scope_manager::{DefinitionKind, ScopeKind},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoImportModuleExports(Box<ImportModuleExportsRule>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Config {
    /// Glob patterns of files that may mix the two.
    exceptions: Vec<String>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports `import` statements in a file that uses `module.exports` or `exports`.
    ///
    /// The file that `main` in `package.json` names is left alone.
    ///
    /// ### Why is this bad?
    ///
    /// Babel and webpack read a file with `import` as an ES module. `module.exports` does not exist
    /// there, so the code fails when it runs.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import { stuff } from "starwars";
    /// module.exports = thing;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import { stuff } from "starwars";
    /// export default thing;
    /// ```
    NoImportModuleExports,
    import,
    suspicious,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow `import` statements next to `module.exports`.",
);

impl Rule for NoImportModuleExports {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        ImportModuleExportsRule::new(value, Original::Import).map(|rule| Self(Box::new(rule)))
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::Import);
    }
}

/// The body of the rule. `rules/import_x/no_import_module_exports.rs` runs it too.
#[derive(Debug, Default, Clone)]
pub struct ImportModuleExportsRule {
    exceptions: Vec<Minimatch>,
}

impl ImportModuleExportsRule {
    /// # Errors
    /// Returns an error for options of the wrong type.
    pub fn new(value: serde_json::Value, original: Original) -> Result<Self, serde_json::Error> {
        let config = serde_json::from_value::<DefaultRuleConfig<Config>>(value)?.into_inner();
        let is_import_x = original == Original::ImportX;
        let options =
            GlobOptions { dot: is_import_x, nocomment: is_import_x, ..GlobOptions::default() };
        let exceptions = config.exceptions.iter().map(|pattern| original.glob(pattern, options));
        Ok(Self { exceptions: exceptions.collect() })
    }

    pub fn run(&self, ctx: &LintContext<'_>, original: Original) {
        let mut imports: Vec<Span> = vec![];
        for node in ctx.nodes().iter() {
            let object = match node.kind() {
                AstKind::ImportDeclaration(import) => {
                    imports.push(import.span);
                    continue;
                }
                AstKind::StaticMemberExpression(member) => &member.object,
                AstKind::ComputedMemberExpression(member) => &member.object,
                AstKind::PrivateFieldExpression(member) => &member.object,
                _ => continue,
            };
            let Expression::Identifier(object) = object.without_parentheses() else { continue };
            if !matches!(object.name.as_str(), "module" | "exports") {
                continue;
            }
            let is_declared = match original {
                Original::Import => is_declared_anywhere(&object.name, ctx),
                Original::ImportX => {
                    declared_variable(ctx, object.node_id()).is_some_and(|variable| {
                        let manager = ctx.scope_manager();
                        let scope = manager.variables[variable].scope;
                        manager.scopes[scope].kind != ScopeKind::Global
                    })
                }
            };
            if is_declared || self.is_exception(ctx, original) {
                continue;
            }
            // Imports below this line do not count
            for import in imports {
                ctx.diagnostic(OxcDiagnostic::warn(
                    "Cannot use import declarations in modules that export using CommonJS (module.exports = 'foo' or exports.bar = 'hi')",
                ).with_label(import));
            }
            return;
        }
    }

    fn is_exception(&self, ctx: &LintContext<'_>, original: Original) -> bool {
        let imports = ImportContext::new(ctx, original);
        self.exceptions.iter().any(|exception| exception.matches(imports.path()))
            || is_entry_point(&imports)
    }
}

/// Whether the innermost scope that declares the name keeps it from being the one of CommonJS.
///
/// `eslint-plugin-import` looks at the whole file, not at what this use of the name means.
fn is_declared_anywhere(name: &str, ctx: &LintContext<'_>) -> bool {
    let manager = ctx.scope_manager();
    let declaration = manager.scopes.iter().rev().find_map(|scope| {
        let variables = scope.variables.iter().map(|variable| &manager.variables[*variable]);
        let mut named = variables.filter(|variable| variable.name == name);
        named.find(|variable| !variable.identifiers.is_empty()).map(|variable| (scope, variable))
    });
    declaration.is_some_and(|(scope, variable)| {
        scope.kind != ScopeKind::Module
            || variable
                .defs
                .first()
                .is_some_and(|definition| definition.kind == DefinitionKind::ImportBinding)
    })
}

/// Whether Node.js loads this file for its package.
fn is_entry_point(imports: &ImportContext<'_, '_>) -> bool {
    let Some(manifest) = imports.settings.find_package_json(imports.path()) else { return false };
    let folder = dirname(&manifest);
    let resolver = Resolver::new(ResolveOptions {
        extensions: [".js", ".json", ".node"].map(ToString::to_string).to_vec(),
        ..ResolveOptions::default()
    });
    resolver
        .resolve(folder, folder)
        .is_ok_and(|found| found.path().to_string_lossy() == imports.path())
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoImportModuleExports>();
}
