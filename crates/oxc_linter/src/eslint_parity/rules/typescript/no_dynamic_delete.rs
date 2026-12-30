use oxc_ast::{
    AstKind,
    ast::{Expression, UnaryOperator},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    AstNode, context::LintContext, eslint_parity::utils::typescript::unparenthesized, rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoDynamicDelete;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `delete` on a property whose name is not written in the code.
    ///
    /// ### Why is this bad?
    ///
    /// An object with changing keys is slower than a `Map` or `Set`, and TypeScript cannot check it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// const ages: Record<string, number> = { ada: 36 };
    /// const name = 'ada';
    /// delete ages[name];
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// const ages = new Map([['ada', 36]]);
    /// ages.delete('ada');
    /// ```
    NoDynamicDelete,
    typescript,
    restriction,
    version = "1.100.0",
    short_description = "Disallow using the `delete` operator on computed key expressions.",
);

impl Rule for NoDynamicDelete {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::UnaryExpression(unary) = node.kind() else { return };
        if unary.operator != UnaryOperator::Delete {
            return;
        }
        let Expression::ComputedMemberExpression(member) = unparenthesized(&unary.argument) else {
            return;
        };
        let key = unparenthesized(&member.expression);
        let is_known = match key {
            Expression::StringLiteral(_) | Expression::NumericLiteral(_) => true,
            Expression::UnaryExpression(it) => {
                it.operator == UnaryOperator::UnaryNegation
                    && matches!(unparenthesized(&it.argument), Expression::NumericLiteral(_))
            }
            _ => false,
        };
        if !is_known {
            let message = "Do not delete dynamically computed property keys.";
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(key.span()));
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoDynamicDelete>();
}
