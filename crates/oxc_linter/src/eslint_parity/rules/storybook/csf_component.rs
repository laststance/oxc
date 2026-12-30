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
pub struct CsfComponent;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires the meta of a story file to set `component`.
    ///
    /// ### Why is this bad?
    ///
    /// Without it Storybook cannot infer controls or write docs for the component.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// export default { title: 'Button' };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// export default { component: Button };
    /// ```
    CsfComponent,
    storybook,
    style,
    version = "1.100.0",
    short_description = "Require the `component` property in meta.",
);

impl Rule for CsfComponent {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::ExportDefaultDeclaration(export) => {
                if let Some(meta) = meta_object(export, node.scope_id(), ctx) {
                    check(meta, export.span, ctx);
                }
            }
            AstKind::CallExpression(call) => {
                if let Some(FactoryMeta::Meta(Some(meta))) =
                    factory_meta(call, node.scope_id(), ctx)
                {
                    check(meta, call.span, ctx);
                }
            }
            _ => {}
        }
    }
}

fn check(meta: &ObjectExpression<'_>, reported: Span, ctx: &LintContext<'_>) {
    if find_property(meta, "component").is_none() {
        ctx.diagnostic(OxcDiagnostic::warn("Missing component property.").with_label(reported));
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<CsfComponent>();
}
