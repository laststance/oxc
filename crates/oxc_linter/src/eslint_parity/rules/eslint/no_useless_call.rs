use oxc_ast::{
    AstKind,
    ast::{Argument, CallExpression, Expression, MemberExpression, UnaryOperator},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode, context::LintContext, eslint_parity::utils::eslint_a::skip_chain_to_member, rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUselessCall;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `.call()` and `.apply()` where a normal call does the same.
    ///
    /// ### Why is this bad?
    ///
    /// A normal call is shorter, faster and easier to read.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// add.call(undefined, 1, 2);
    /// list.add.apply(list, [1, 2]);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// add(1, 2);
    /// list.add(1, 2);
    /// add.call(other, 1, 2);
    /// ```
    NoUselessCall,
    eslint,
    perf,
    tokens,
    version = "1.100.0",
    short_description = "Disallow unnecessary calls to `.call()` and `.apply()`.",
);

/// The object and the name of the method in `f.call(...)` or `f.apply(this, [...])`.
fn call_or_apply<'n, 'a>(call: &'n CallExpression<'a>) -> Option<(&'n Expression<'a>, &'n str)> {
    let MemberExpression::StaticMemberExpression(member) = skip_chain_to_member(&call.callee)?
    else {
        return None;
    };
    let name = member.property.name.as_str();
    let is_checked = match name {
        "call" => !call.arguments.is_empty(),
        "apply" => {
            call.arguments.len() == 2
                && call.arguments[1].as_expression().is_some_and(|argument| {
                    matches!(argument.without_parentheses(), Expression::ArrayExpression(_))
                })
        }
        _ => false,
    };
    is_checked.then_some((&member.object, name))
}

fn is_null_or_undefined(argument: &Argument) -> bool {
    match argument.as_expression().map(Expression::without_parentheses) {
        Some(Expression::NullLiteral(_)) => true,
        Some(Expression::Identifier(id)) => id.name == "undefined",
        Some(Expression::UnaryExpression(unary)) => unary.operator == UnaryOperator::Void,
        _ => false,
    }
}

/// Whether two pieces of code are the same except for spaces and comments.
fn has_equal_tokens(left: Span, right: Span, ctx: &LintContext) -> bool {
    let source_code = ctx.source_code();
    let (left, right) = (source_code.tokens_in(left), source_code.tokens_in(right));
    left.len() == right.len()
        && left.iter().zip(right).all(|(left, right)| {
            left.kind() == right.kind() && source_code.value(left) == source_code.value(right)
        })
}

impl Rule for NoUselessCall {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::CallExpression(call) = node.kind() else { return };
        let Some((applied, name)) = call_or_apply(call) else { return };
        let this = &call.arguments[0];
        let is_same_this = match skip_chain_to_member(applied) {
            Some(member) => {
                let object = member.object().without_parentheses().span();
                let this = this
                    .as_expression()
                    .map_or_else(|| this.span(), |this| this.without_parentheses().span());
                has_equal_tokens(object, this, ctx)
            }
            None => is_null_or_undefined(this),
        };
        if is_same_this {
            ctx.diagnostic(
                OxcDiagnostic::warn(format!("Unnecessary '.{name}()'.")).with_label(call.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUselessCall>();
}
