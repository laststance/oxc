use oxc_ast::{AstKind, ast::ImportDeclarationSpecifier};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        import::Original,
        import_export_map::ExportMap,
        import_exported::Module,
        import_file::ImportContext,
        import_module_info::{Kind, KindOf, ModuleInfo},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoNamedAsDefault;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports a default import that has the name of another export of the same module.
    ///
    /// ### Why is this bad?
    ///
    /// The braces are easy to forget. The import then holds the default export, and the name says
    /// that it is something else.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// // a.js: export default 1; export const value = 2;
    /// import value from "./a";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// // a.js: export default 1; export const value = 2;
    /// import a, { value } from "./a";
    /// ```
    NoNamedAsDefault,
    import,
    suspicious,
    version = "1.100.0",
    short_description = "Disallow a default import under the name of another export.",
);

impl Rule for NoNamedAsDefault {
    fn run_once(&self, ctx: &LintContext) {
        check(ctx, Original::Import);
    }
}

/// The body of the rule. `rules/import_x/no_named_as_default.rs` runs it too.
pub fn check(ctx: &LintContext, original: Original) {
    let imports = ImportContext::new(ctx, original);
    for node in ctx.nodes().iter() {
        let AstKind::ImportDeclaration(import) = node.kind() else { continue };
        for specifier in import.specifiers.iter().flatten() {
            let ImportDeclarationSpecifier::ImportDefaultSpecifier(specifier) = specifier else {
                continue;
            };
            let name = specifier.local.name.as_str();
            let Some(module) = imports.module_without_error(&import.source) else { continue };
            if !module.get("default", &imports).is_found() || !module.has(name, &imports) {
                continue;
            }
            let (is_mistake, kind) = match &module {
                Module::Import(map) => (!is_same_reexport(map, name, &imports), "import"),
                Module::ImportX(info) => {
                    (is_confusing(info, name, import.import_kind.is_type(), &imports), "export")
                }
            };
            if is_mistake {
                ctx.diagnostic(
                    OxcDiagnostic::warn(format!(
                        "Using exported name '{name}' as identifier for default {kind}."
                    ))
                    .with_label(specifier.span),
                );
            }
        }
    }
}

/// Whether the name and the default export both come from the same file.
fn is_same_reexport(map: &ExportMap, name: &str, imports: &ImportContext) -> bool {
    let path_of = |name: &str| {
        let reexport = map.reexports.get(name)?;
        Some(imports.export_map_of(&reexport.target, &map.path)?.path.clone())
    };
    path_of(name).is_some_and(|path| path_of("default") == Some(path))
}

/// Whether the file itself exports both, and an import of the name would give a value.
fn is_confusing(info: &ModuleInfo, name: &str, is_type: bool, imports: &ImportContext) -> bool {
    let is_kind = |name: &str, kind| info.kind(name, false, imports) == KindOf::Known(kind);
    info.has_explicit("default")
        && info.has_explicit(name)
        && (is_type || !is_kind(name, Kind::Type) || !is_kind("default", Kind::Value))
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoNamedAsDefault>();
}
