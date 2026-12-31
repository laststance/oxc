use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    AstNode, context::LintContext,
    eslint_parity::utils::typescript_extends::array_constructor_arguments, rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoArrayConstructor;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows the `Array` constructor, except for one argument or with a type argument.
    ///
    /// ### Why is this bad?
    ///
    /// `Array(1, 2)` and `[1, 2]` say the same, and the literal is clearer.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// new Array(0, 1, 2);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// new Array<number>(0, 1, 2);
    /// new Array(5);
    /// ```
    NoArrayConstructor,
    typescript,
    pedantic,
    tokens,
    fix,
    version = "1.100.0",
    short_description = "Disallow generic `Array` constructors.",
);

impl Rule for NoArrayConstructor {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let (span, callee, arguments, has_type_arguments) = match node.kind() {
            AstKind::CallExpression(call) => {
                (call.span, &call.callee, call.arguments.len(), call.type_arguments.is_some())
            }
            AstKind::NewExpression(call) => {
                (call.span, &call.callee, call.arguments.len(), call.type_arguments.is_some())
            }
            _ => return,
        };
        let callee = callee.without_parentheses();
        if arguments == 1
            || has_type_arguments
            || !matches!(callee, Expression::Identifier(id) if id.name == "Array")
        {
            return;
        }
        ctx.diagnostic_with_fix(
            OxcDiagnostic::warn("The array literal notation [] is preferable.").with_label(span),
            |fixer| {
                let arguments = array_constructor_arguments(span, callee.span().end, ctx);
                let arguments = arguments.map_or("", |arguments| ctx.source_range(arguments));
                fixer.replace(span, format!("[{arguments}]"))
            },
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoArrayConstructor>();
}
