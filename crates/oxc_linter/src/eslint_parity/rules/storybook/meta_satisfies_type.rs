use oxc_ast::{
    AstKind,
    ast::{ObjectExpression, TSType},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::storybook::meta_object,
    fixer::{RuleFix, RuleFixer},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct MetaSatisfiesType;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires the meta of a story file to use `satisfies Meta`.
    ///
    /// ### Why is this bad?
    ///
    /// A type annotation or `as` widens or silences the type, so that stories lose the types of
    /// their args.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// const meta: Meta<typeof Button> = { component: Button };
    /// export default meta;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// const meta = { component: Button } satisfies Meta<typeof Button>;
    /// export default meta;
    /// ```
    MetaSatisfiesType,
    storybook,
    style,
    fix = fix,
    version = "1.100.0",
    short_description = "Require meta to use `satisfies Meta`.",
);

impl Rule for MetaSatisfiesType {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::ExportDefaultDeclaration(export) = node.kind() else { return };
        let Some(meta) = meta_object(export, node.scope_id(), ctx) else { return };
        // ESLint sees no parentheses, so the parent is the first node outside them
        let parent = ctx
            .nodes()
            .ancestor_kinds(meta.node_id.get())
            .find(|kind| !matches!(kind, AstKind::ParenthesizedExpression(_)));
        if matches!(parent, Some(AstKind::TSSatisfiesExpression(_))) {
            return;
        }
        let diagnostic = OxcDiagnostic::warn("CSF Meta should use `satisfies` for type safety")
            .with_label(meta.span);
        match parent {
            // `{} as Meta`
            Some(AstKind::TSAsExpression(assertion)) => {
                ctx.diagnostic_with_fix(diagnostic, |fixer| {
                    let text = format!(
                        "{} satisfies {}",
                        object_text(meta, ctx),
                        type_text(&assertion.type_annotation, ctx)
                    );
                    fixer.replace(assertion.span, text)
                });
            }
            // `const meta: Meta = {}`
            Some(AstKind::VariableDeclarator(declarator)) => {
                let Some(annotation) = &declarator.type_annotation else {
                    ctx.diagnostic(diagnostic);
                    return;
                };
                ctx.diagnostic_with_fix(diagnostic, |fixer| {
                    move_annotation(&fixer, meta, annotation.span, &annotation.type_annotation, ctx)
                });
            }
            _ => ctx.diagnostic(diagnostic),
        }
    }
}

/// Removes `: Type` and writes `satisfies Type` after the object.
fn move_annotation<'a>(
    fixer: &RuleFixer<'_, 'a>,
    meta: &ObjectExpression<'a>,
    annotation: oxc_span::Span,
    annotated: &TSType<'a>,
    ctx: &LintContext<'a>,
) -> RuleFix {
    let mut fix = fixer.new_fix_with_capacity(2);
    fix.push(fixer.delete_range(annotation));
    fix.push(fixer.insert_text_after(meta, format!(" satisfies {}", type_text(annotated, ctx))));
    fix.with_message("Use `satisfies`")
}

/// The object with its innermost parentheses, if it has any.
fn object_text<'a>(meta: &ObjectExpression<'a>, ctx: &LintContext<'a>) -> &'a str {
    match ctx.nodes().parent_kind(meta.node_id.get()) {
        AstKind::ParenthesizedExpression(parentheses) => ctx.source_range(parentheses.span),
        _ => ctx.source_range(meta.span),
    }
}

/// The type with its innermost parentheses, if it has any.
fn type_text<'a>(mut annotated: &TSType<'a>, ctx: &LintContext<'a>) -> &'a str {
    while let TSType::TSParenthesizedType(outer) = annotated
        && matches!(outer.type_annotation, TSType::TSParenthesizedType(_))
    {
        annotated = &outer.type_annotation;
    }
    ctx.source_range(annotated.span())
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<MetaSatisfiesType>();
}
