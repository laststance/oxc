use oxc_ast::{
    AstKind,
    ast::{ChainElement, Expression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct NoJsxIife;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows immediately invoked function expressions inside JSX.
    ///
    /// ### Why is this bad?
    ///
    /// A function that is written and called in place hides logic in the markup.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <div>{(() => user.name)()}</div>
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// const name = user.name;
    /// <div>{name}</div>
    /// ```
    NoJsxIife,
    laststance_react_next,
    style,
    version = "1.100.0",
    short_description = "Disallow immediately invoked function expressions inside JSX.",
);

impl Rule for NoJsxIife {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXExpressionContainer(container) = node.kind() else { return };
        let Some(expression) = container.expression.as_expression() else { return };
        let expression = expression.without_parentheses();
        let call = match expression {
            Expression::CallExpression(call) => call,
            // `(() => x)?.()` is a call inside a chain
            Expression::ChainExpression(chain) => {
                let ChainElement::CallExpression(call) = &chain.expression else { return };
                call
            }
            _ => return,
        };
        if matches!(
            call.callee.without_parentheses(),
            Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_)
        ) {
            ctx.diagnostic(
                OxcDiagnostic::warn(
                    "Do not use immediately invoked function expressions inside JSX. Move the logic outside JSX and reference the computed value instead.",
                )
                .with_label(expression.span()),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoJsxIife>();
}
