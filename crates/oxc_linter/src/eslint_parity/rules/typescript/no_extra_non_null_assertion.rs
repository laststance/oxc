use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{AstNode, context::LintContext, eslint_parity::utils::estree_nodes, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct NoExtraNonNullAssertion;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a `!` that does nothing.
    ///
    /// ### Why is this bad?
    ///
    /// A second `!`, or a `!` in front of `?.`, changes nothing and confuses the reader.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// const bar = foo!!.bar;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// const bar = foo!.bar;
    /// ```
    NoExtraNonNullAssertion,
    typescript,
    correctness,
    fix,
    version = "1.100.0",
    short_description = "Disallow extra non-null assertions.",
);

impl Rule for NoExtraNonNullAssertion {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::TSNonNullExpression(assertion) = node.kind() else { return };
        let is_node = |expression: &Expression| estree_nodes::is_expression(expression, node.id());
        let is_extra = match estree_nodes::parent(node.id(), ctx).kind() {
            AstKind::TSNonNullExpression(_) => true,
            AstKind::CallExpression(call) => call.optional && is_node(&call.callee),
            AstKind::StaticMemberExpression(member) => member.optional && is_node(&member.object),
            AstKind::ComputedMemberExpression(member) => member.optional && is_node(&member.object),
            AstKind::PrivateFieldExpression(member) => member.optional && is_node(&member.object),
            _ => false,
        };
        if !is_extra {
            return;
        }
        ctx.diagnostic_with_fix(
            OxcDiagnostic::warn("Forbidden extra non-null assertion.").with_label(assertion.span),
            |fixer| {
                // The last character is the `!`
                fixer.delete_range(Span::new(assertion.span.end - 1, assertion.span.end))
            },
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoExtraNonNullAssertion>();
}
