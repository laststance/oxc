use oxc_ast::{
    AstKind,
    ast::{Argument, Expression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;
use oxc_syntax::operator::UnaryOperator;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        eslint_a::{skip_chain_to_member, static_member_name},
        eslint_b::equal_tokens,
        estree_nodes::identifier_name,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct PreferSpread;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires spread syntax instead of `.apply()` for a list of arguments.
    ///
    /// ### Why is this bad?
    ///
    /// `fn(...args)` says the same as `fn.apply(undefined, args)` and is easier to read.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// foo.apply(undefined, args);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// foo(...args);
    /// ```
    PreferSpread,
    eslint,
    style,
    tokens,
    version = "1.100.0",
    short_description = "Require spread operators instead of `.apply()`.",
);

/// Matches `null`, `undefined` and `void 0`.
fn is_null_or_undefined(expression: &Expression) -> bool {
    match expression.without_parentheses() {
        Expression::NullLiteral(_) => true,
        Expression::UnaryExpression(unary) => unary.operator == UnaryOperator::Void,
        expression => identifier_name(expression) == Some("undefined"),
    }
}

impl Rule for PreferSpread {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::CallExpression(call) = node.kind() else { return };
        let [this_argument, list] = call.arguments.as_slice() else { return };
        // A list that is written out needs no spread
        if matches!(list, Argument::SpreadElement(_))
            || matches!(
                list.as_expression().map(Expression::without_parentheses),
                Some(Expression::ArrayExpression(_))
            )
        {
            return;
        }
        let Some(callee) = skip_chain_to_member(&call.callee) else { return };
        if static_member_name(callee).is_none_or(|name| name != "apply") {
            return;
        }
        // The call keeps its `this` only if the first argument is the object of the function
        let object = callee.object().without_parentheses();
        let keeps_this = match skip_chain_to_member(object) {
            Some(applied) => equal_tokens(
                &ctx.source_code(),
                applied.object().without_parentheses().span(),
                this_argument.as_expression().map_or_else(
                    || this_argument.span(),
                    |argument| argument.without_parentheses().span(),
                ),
                ctx.source_type().is_typescript(),
            ),
            None => this_argument.as_expression().is_some_and(is_null_or_undefined),
        };
        if keeps_this {
            ctx.diagnostic(
                OxcDiagnostic::warn("Use the spread operator instead of '.apply()'.")
                    .with_label(call.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferSpread>();
}
