use oxc_ast::{AstKind, ast::ObjectExpression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::storybook::{FactoryMeta, factory_meta, find_property, meta_object},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoTitlePropertyInMeta;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a `title` in the meta of a story file.
    ///
    /// ### Why is this bad?
    ///
    /// Storybook builds the title from the file path. A written one goes stale when the file
    /// moves.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// export default { title: 'Components/Button', component: Button };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// export default { component: Button };
    /// ```
    NoTitlePropertyInMeta,
    storybook,
    style,
    suggestion,
    version = "1.100.0",
    short_description = "Disallow a `title` property in meta.",
);

impl Rule for NoTitlePropertyInMeta {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::ExportDefaultDeclaration(export) => {
                if let Some(meta) = meta_object(export, node.scope_id(), ctx) {
                    check(meta, ctx);
                }
            }
            AstKind::CallExpression(call) => {
                if let Some(FactoryMeta::Meta(Some(meta))) =
                    factory_meta(call, node.scope_id(), ctx)
                {
                    check(meta, ctx);
                }
            }
            _ => {}
        }
    }
}

fn check<'a>(meta: &ObjectExpression<'a>, ctx: &LintContext<'a>) {
    let Some(title) = find_property(meta, "title") else { return };
    // Only a comma that touches the property goes with it
    let has_comma = ctx.source_text()[title.span.end as usize..].starts_with(',');
    let removed = Span::new(title.span.start, title.span.end + u32::from(has_comma));
    ctx.diagnostic_with_suggestion(
        OxcDiagnostic::warn("CSF3 does not need a title in meta").with_label(title.span),
        |fixer| fixer.delete_range(removed).with_message("Remove title property from meta"),
    );
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoTitlePropertyInMeta>();
}
