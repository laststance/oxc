use oxc_ast::{
    AstKind,
    ast::{Argument, Expression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_type_aware::ast::SymbolFlags;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes::identifier_name,
        ts_api_utils::{call_signatures, is_symbol_flag_set},
        type_utils::is_builtin_symbol_like,
        typescript::{is_reference_to_global_function, unparenthesized},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoImpliedEval;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `Function('code')` and functions such as `setTimeout` with a value that is no
    /// function.
    ///
    /// Unlike the rule of ESLint, it knows types, so it also finds a variable that holds text.
    ///
    /// ### Why is this bad?
    ///
    /// The browser runs the text as code. If a user can change the text, they can run what they want.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// setTimeout('alert(1)', 100);
    ///
    /// const add = new Function('a', 'b', 'return a + b');
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// setTimeout(() => alert(1), 100);
    /// ```
    NoImpliedEval,
    typescript,
    correctness,
    types,
    version = "1.100.0",
    short_description = "Disallow the use of `eval()`-like functions.",
);

impl Rule for NoImpliedEval {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::CallExpression(it) => {
                check(node.id(), it.span, &it.callee, &it.arguments, ctx);
            }
            AstKind::NewExpression(it) => {
                check(node.id(), it.span, &it.callee, &it.arguments, ctx);
            }
            _ => {}
        }
    }
}

fn check<'a>(
    node: NodeId,
    span: Span,
    callee: &'a Expression<'a>,
    arguments: &'a [Argument<'a>],
    ctx: &LintContext<'a>,
) {
    let Some(name) = callee_name(unparenthesized(callee)) else { return };
    if name == "Function" {
        let types = ctx.types();
        let ty = types.type_of(callee);
        if ty.symbol().is_none()
            || is_builtin_symbol_like(
                types.program,
                &mut types.checker(),
                ty,
                &["FunctionConstructor"],
            )
        {
            let message = "Implied eval. Do not use the Function constructor to create functions.";
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
        }
        return;
    }
    if !matches!(name, "execScript" | "setImmediate" | "setInterval" | "setTimeout") {
        return;
    }
    let Some(handler) = arguments.first() else { return };
    if is_function(handler, ctx) || !is_reference_to_global_function(name, node, span, ctx) {
        return;
    }
    let span = match handler {
        Argument::SpreadElement(it) => it.span,
        handler => unparenthesized(handler.to_expression()).span(),
    };
    ctx.diagnostic(
        OxcDiagnostic::warn("Implied eval. Consider passing a function.").with_label(span),
    );
}

/// `setTimeout`, also in `window.setTimeout` or `window['setTimeout']`.
fn callee_name<'a>(callee: &'a Expression<'a>) -> Option<&'a str> {
    let is_global = |object: &'a Expression<'a>| {
        identifier_name(object)
            .is_some_and(|name| matches!(name, "global" | "globalThis" | "window"))
    };
    match callee {
        Expression::Identifier(it) => Some(it.name.as_str()),
        Expression::StaticMemberExpression(it) if is_global(&it.object) => {
            Some(it.property.name.as_str())
        }
        Expression::ComputedMemberExpression(it) if is_global(&it.object) => {
            match unparenthesized(&it.expression) {
                // The original does not ask whether the name is in `[…]`
                Expression::Identifier(it) => Some(it.name.as_str()),
                Expression::StringLiteral(it) => it.value.as_str(),
                _ => None,
            }
        }
        _ => None,
    }
}

fn is_function<'a>(handler: &'a Argument<'a>, ctx: &LintContext<'a>) -> bool {
    let handler = match handler {
        Argument::SpreadElement(it) => return is_function_type(AstKind::SpreadElement(it), ctx),
        handler => unparenthesized(handler.to_expression()),
    };
    match handler {
        Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_) => true,
        Expression::TemplateLiteral(_) => false,
        literal if literal.is_literal() => false,
        Expression::CallExpression(it) if is_bind(&it.callee) => true,
        handler => is_function_type(AstKind::from_expression(handler), ctx),
    }
}

fn is_function_type<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
    let types = ctx.types();
    let ty = types.type_at(node);
    let is_declared = ty.symbol().is_some_and(|symbol| {
        is_symbol_flag_set(symbol, SymbolFlags::Function | SymbolFlags::Method)
    });
    let mut checker = types.checker();
    is_declared
        || is_builtin_symbol_like(types.program, &mut checker, ty, &["Function"])
        || !call_signatures(&mut checker, ty).is_empty()
}

/// Whether the called function is `bind`, which gives back a function.
fn is_bind(callee: &Expression<'_>) -> bool {
    match unparenthesized(callee) {
        Expression::Identifier(it) => it.name == "bind",
        Expression::StaticMemberExpression(it) => it.property.name == "bind",
        Expression::ComputedMemberExpression(it) => is_bind(&it.expression),
        _ => false,
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoImpliedEval>();
}
