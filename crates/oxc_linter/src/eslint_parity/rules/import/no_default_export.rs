use oxc_ast::{AstKind, ast::ModuleExportName};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes::is_module,
        import::Original,
        import_module::name_of,
        import_statements::{NamedExport, is_in_module_block},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoDefaultExport;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports default exports.
    ///
    /// ### Why is this bad?
    ///
    /// Every file can import a default export under another name. A named export keeps its name, so
    /// editors and searches find all uses.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// export default function a() {}
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// export function a() {}
    /// ```
    NoDefaultExport,
    import,
    restriction,
    tokens,
    version = "1.100.0",
    short_description = "Disallow default exports.",
);

impl Rule for NoDefaultExport {
    fn run_once(&self, ctx: &LintContext) {
        check(ctx, Original::Import);
    }
}

/// The body of the rule. `rules/import_x/no_default_export.rs` runs it too.
pub fn check(ctx: &LintContext, original: Original) {
    if !is_module(ctx) {
        return;
    }
    let is_import_x = original == Original::ImportX;
    let is_skipped = |node: NodeId| is_import_x && is_in_module_block(node, ctx);
    // The second word of the statement, which is `default` most of the time
    let report = |span: Span, message: String| {
        let source_code = ctx.source_code();
        let second = source_code.token_after(span.start).map_or(span, |first| {
            source_code
                .token_after(first.end())
                .map_or(span, |second| Span::new(second.start(), second.end()))
        });
        ctx.diagnostic(OxcDiagnostic::warn(message).with_label(second));
    };
    for node in ctx.nodes().iter() {
        match node.kind() {
            AstKind::ExportDefaultDeclaration(export) if !is_skipped(node.id()) => {
                report(export.span, "Prefer named exports.".to_string());
            }
            AstKind::ExportAllDeclaration(export) if is_import_x && !is_skipped(node.id()) => {
                if export.exported.as_ref().is_some_and(|name| name_of(name) == "default") {
                    report(export.span, "Prefer named exports.".to_string());
                }
            }
            kind => {
                let Some(export) = NamedExport::new(kind) else { continue };
                if is_skipped(node.id()) {
                    continue;
                }
                for specifier in export.specifiers {
                    if name_of(&specifier.exported) != "default" {
                        continue;
                    }
                    let local = match &specifier.local {
                        ModuleExportName::StringLiteral(_) if !is_import_x => {
                            "undefined".to_string()
                        }
                        local => name_of(local),
                    };
                    report(
                        export.span,
                        format!(
                            "Do not alias `{local}` as `default`. Just export `{local}` itself instead."
                        ),
                    );
                }
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoDefaultExport>();
}
