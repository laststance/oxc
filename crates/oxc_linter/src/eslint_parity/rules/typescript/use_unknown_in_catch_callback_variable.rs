use oxc_ast::{
    AstKind,
    ast::{Argument, BindingPattern, CallExpression, Expression, TSTypeAnnotation},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};
use oxc_type_aware::{
    checker::{Checker, Type, TypeFlags},
    core::P,
};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ts_api_utils::{
            get_call_signatures_of_type, is_rest_parameter, is_thenable_type, is_type_flag_set,
            union_constituents,
        },
        typescript::{
            FunctionNode, get_static_member_access_value, member_object, unparenthesized,
        },
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct UseUnknownInCatchCallbackVariable;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires the type `unknown` for the parameter of a function that handles a rejected promise.
    ///
    /// ### Why is this bad?
    ///
    /// A promise can reject with any value. TypeScript gives the parameter the type `any`, so nothing
    /// checks how the code uses it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// Promise.reject(new Error('no')).catch(error => {
    ///   console.log(error.message);
    /// });
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// Promise.reject(new Error('no')).catch((error: unknown) => {
    ///   if (error instanceof Error) console.log(error.message);
    /// });
    /// ```
    UseUnknownInCatchCallbackVariable,
    typescript,
    restriction,
    suggestion,
    tokens,
    types,
    version = "1.100.0",
    short_description = "Enforce typing arguments in Promise rejection callbacks as `unknown`.",
);

impl Rule for UseUnknownInCatchCallbackVariable {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::CallExpression(call) = node.kind() else { return };
        let Some((variable, handler)) = rejection_handler(call, ctx) else { return };
        let callee = unparenthesized(&call.callee);
        let Some(object) = member_object(callee) else { return };
        let types = ctx.types();
        let is_promise = {
            let callee = types.ts_expression(callee);
            let ty = types.type_of(object);
            is_thenable_type(&mut types.checker(), callee, ty)
        };
        if is_promise {
            check_handler(variable, handler, ctx);
        }
    }
}

/// The function for the rejection, and how the message calls its parameter.
fn rejection_handler<'a>(
    call: &'a CallExpression<'a>,
    ctx: &LintContext<'a>,
) -> Option<(&'static str, &'a Expression<'a>)> {
    let callee = unparenthesized(&call.callee);
    member_object(callee)?;
    let (index, variable) = match get_static_member_access_value(callee, ctx)?.as_str() {
        "catch" => (0, "`catch` callback variable"),
        "then" => (1, "`then` rejection callback variable"),
        _ => return None,
    };
    let arguments = call.arguments.get(..=index)?;
    // Nobody knows how many arguments `...` stands for
    if arguments.iter().any(Argument::is_spread) {
        return None;
    }
    Some((variable, arguments[index].as_expression()?))
}

/// Looks for functions in every value that the expression can have.
fn check_handler<'a>(variable: &str, handler: &'a Expression<'a>, ctx: &LintContext<'a>) {
    let handler = unparenthesized(handler);
    match handler {
        Expression::LogicalExpression(it) => {
            check_handler(variable, &it.left, ctx);
            check_handler(variable, &it.right, ctx);
        }
        Expression::SequenceExpression(it) => {
            if let Some(last) = it.expressions.last() {
                check_handler(variable, last, ctx);
            }
        }
        Expression::ConditionalExpression(it) => {
            check_handler(variable, &it.consequent, ctx);
            check_handler(variable, &it.alternate, ctx);
        }
        Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_) => {
            let ty = ctx.types().type_of(handler);
            if takes_other_than_unknown(&mut ctx.types().checker(), ty)
                && let Some(function) = FunctionNode::from_expression(handler)
            {
                report(variable, function, ctx);
            }
        }
        _ => {}
    }
}

fn takes_other_than_unknown(checker: &mut Checker, ty: P<Type>) -> bool {
    let signatures: Vec<_> = union_constituents(&ty)
        .iter()
        .flat_map(|part| get_call_signatures_of_type(checker, *part))
        .collect();
    signatures.into_iter().any(|signature| {
        let Some(parameter) = signature.parameters().first() else { return false };
        let mut ty = checker.get_type_of_symbol(*parameter);
        if is_rest_parameter(*parameter) {
            if !checker.is_array_type(ty) && !ty.is_tuple_type() {
                return true;
            }
            let Some(first) = checker.get_type_arguments(ty).first() else { return true };
            ty = *first;
        }
        !is_type_flag_set(ty, TypeFlags::Unknown)
    })
}

fn report<'a>(variable: &str, function: FunctionNode<'a>, ctx: &LintContext<'a>) {
    let params = function.params();
    let message = format!("Prefer the safe `: unknown` for a {variable}.");
    let this = match function {
        FunctionNode::Function(it) => it.this_param.as_deref(),
        FunctionNode::Arrow(_) => None,
    };
    // `this` counts as the first parameter in ESTree
    if let Some(it) = this {
        return suggest_type(
            message,
            it.span,
            it.this_span.end,
            it.type_annotation.as_deref(),
            ctx,
        );
    }
    if let Some(it) = params.items.first() {
        return match &it.pattern {
            BindingPattern::ArrayPattern(_) => {
                let message = format!("{message} The thrown error may not be iterable.");
                ctx.diagnostic(OxcDiagnostic::warn(message).with_label(it.span));
            }
            BindingPattern::ObjectPattern(_) => {
                let message = format!(
                    "{message} The thrown error may be nullable, or may not have the expected shape."
                );
                ctx.diagnostic(OxcDiagnostic::warn(message).with_label(it.span));
            }
            pattern => {
                let name = pattern.span();
                let has_no_parentheses = params.items.len() == 1
                    && params.rest.is_none()
                    && matches!(function, FunctionNode::Arrow(_))
                    && !is_in_parentheses(it.span, ctx);
                if has_no_parentheses {
                    let diagnostic = OxcDiagnostic::warn(message).with_label(it.span);
                    ctx.diagnostic_with_suggestion(diagnostic, |fixer| {
                        let fixer = fixer.for_multifix();
                        let mut fix = fixer.new_fix_with_capacity(2);
                        fix.push(fixer.insert_text_before_range(name, "("));
                        fix.push(fixer.insert_text_after_range(name, ": unknown)"));
                        fix.with_message(ADD_TYPE)
                    });
                    return;
                }
                // `error?` belongs together
                let end = if it.optional { it.span.end } else { name.end };
                suggest_type(message, it.span, end, it.type_annotation.as_deref(), ctx);
            }
        };
    }
    let Some(rest) = &params.rest else { return };
    let diagnostic = OxcDiagnostic::warn(message).with_label(rest.span);
    match &rest.type_annotation {
        Some(annotation) => ctx.diagnostic_with_suggestion(diagnostic, |fixer| {
            fixer
                .replace(annotation.span, ": [unknown]")
                .with_message("Change existing type annotation to `: [unknown]`.")
        }),
        None => ctx.diagnostic_with_suggestion(diagnostic, |fixer| {
            fixer.insert_text_after_range(rest.rest.span, ": [unknown]").with_message(
                "Add an explicit `: [unknown]` type annotation to the rejection callback rest variable.",
            )
        }),
    }
}

const ADD_TYPE: &str =
    "Add an explicit `: unknown` type annotation to the rejection callback variable.";

/// Whether the only parameter is right between parentheses. A `,` behind it counts as none.
fn is_in_parentheses(parameter: Span, ctx: &LintContext<'_>) -> bool {
    let source = ctx.source_code();
    let is_token = |token: Option<&oxc_parser::Token>, text: &str| {
        token.is_some_and(|token| source.value(token) == text)
    };
    is_token(source.token_before(parameter.start), "(")
        && is_token(source.token_after(parameter.end), ")")
}

fn suggest_type(
    message: String,
    span: Span,
    name_end: u32,
    annotation: Option<&TSTypeAnnotation<'_>>,
    ctx: &LintContext<'_>,
) {
    let diagnostic = OxcDiagnostic::warn(message).with_label(span);
    match annotation {
        Some(annotation) => ctx.diagnostic_with_suggestion(diagnostic, |fixer| {
            fixer
                .replace(annotation.span, ": unknown")
                .with_message("Change existing type annotation to `: unknown`.")
        }),
        None => ctx.diagnostic_with_suggestion(diagnostic, |fixer| {
            fixer
                .insert_text_after_range(Span::new(span.start, name_end), ": unknown")
                .with_message(ADD_TYPE)
        }),
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<UseUnknownInCatchCallbackVariable>();
}
