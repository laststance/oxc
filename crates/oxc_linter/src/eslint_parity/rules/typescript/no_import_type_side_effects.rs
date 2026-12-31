use oxc_ast::{
    AstKind,
    ast::{ImportDeclarationSpecifier, ImportOrExportKind},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::{GetSpan, Span};

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct NoImportTypeSideEffects;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a top-level `type` when every specifier of an import has one.
    ///
    /// ### Why is this bad?
    ///
    /// With `verbatimModuleSyntax` such an import stays in the output as `import "mod"`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// import { type A } from "mod";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// import type { A } from "mod";
    /// ```
    NoImportTypeSideEffects,
    typescript,
    restriction,
    tokens,
    fix,
    version = "1.100.0",
    short_description = "Enforce the use of the top-level import type qualifier.",
);

impl Rule for NoImportTypeSideEffects {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::ImportDeclaration(declaration) = node.kind() else { return };
        if declaration.import_kind == ImportOrExportKind::Type {
            return;
        }
        let Some(specifiers) = &declaration.specifiers else { return };
        if specifiers.is_empty() {
            return;
        }
        let mut imported = Vec::with_capacity(specifiers.len());
        for specifier in specifiers {
            let ImportDeclarationSpecifier::ImportSpecifier(specifier) = specifier else { return };
            if specifier.import_kind != ImportOrExportKind::Type {
                return;
            }
            imported.push((specifier.span, specifier.imported.span()));
        }
        let diagnostic = OxcDiagnostic::warn(
            "TypeScript will only remove the inline type specifiers which will leave behind a \
             side effect import at runtime. Convert this to a top-level type qualifier to \
             properly remove the entire import.",
        )
        .with_label(declaration.span);
        ctx.diagnostic_with_fix(diagnostic, |fixer| {
            let source_code = ctx.source_code();
            let mut fix = fixer.new_fix_with_capacity(imported.len() + 1);
            if let Some(keyword) = source_code
                .find_token_after(declaration.span.start, |token| token.kind() == Kind::Import)
            {
                fix.push(fixer.insert_text_after(&keyword.span(), " type"));
            }
            for (specifier, name) in &imported {
                let qualifier = source_code
                    .find_token_after(specifier.start, |token| source_code.value(token) == "type");
                if let Some(qualifier) = qualifier {
                    fix.push(fixer.delete_range(Span::new(qualifier.start(), name.start)));
                }
            }
            fix.with_message("Use a top-level `import type`")
        });
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoImportTypeSideEffects>();
}
