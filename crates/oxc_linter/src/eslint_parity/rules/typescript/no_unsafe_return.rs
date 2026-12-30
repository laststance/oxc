use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};
use oxc_type_aware::{ast::Kind as TsKind, checker::TypeFlags};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ts_api_utils::{call_signatures, get_call_signatures_of_type, is_intrinsic_error_type},
        type_utils::{
            AnyType, TypeText, discriminate_any_type, get_contextual_type, is_type_flag_set,
            is_type_unknown_array_type, is_type_unknown_type, is_unsafe_assignment,
        },
        typescript::{
            FunctionNode, constrained_type_of, get_parent_function_node, is_any_this,
            unparenthesized,
        },
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUnsafeReturn;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows returning a value of type `any`, `any[]` or `Promise<any>` from a function. It also
    /// reports a type argument of `any` where the return type names another type.
    ///
    /// ### Why is this bad?
    ///
    /// The callers of the function get `any`, so TypeScript stops checking what they do with the
    /// result.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// function foo() {
    ///   return 1 as any;
    /// }
    ///
    /// const getNames = (): Set<string> => new Set<any>([1]);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// function foo() {
    ///   return 1;
    /// }
    ///
    /// // `unknown` makes the callers check the value
    /// function parse(text: string): unknown {
    ///   return JSON.parse(text);
    /// }
    /// ```
    NoUnsafeReturn,
    typescript,
    pedantic,
    types,
    version = "1.100.0",
    short_description = "Disallow returning a value with type `any` from a function.",
);

impl Rule for NoUnsafeReturn {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::ArrowFunctionExpression(it) => {
                if let Some(body) = it.body.as_expression() {
                    let span = unparenthesized(body).span();
                    check_return(body, span, FunctionNode::Arrow(it), ctx);
                }
            }
            AstKind::ReturnStatement(it) => {
                if let Some(argument) = &it.argument
                    && let Some(function) = get_parent_function_node(node.id(), ctx)
                {
                    check_return(argument, it.span, function, ctx);
                }
            }
            _ => {}
        }
    }
}

fn check_return<'a>(
    returned: &'a Expression<'a>,
    span: Span,
    function: FunctionNode<'a>,
    ctx: &LintContext<'a>,
) {
    let types = ctx.types();
    let node = types.ts_expression(returned);
    let ty = types.type_of(returned);
    let function_node = types.ts_node(function.kind());
    let any_or_unknown = TypeFlags::Any | TypeFlags::Unknown;
    let message = {
        let mut checker = types.checker();
        let checker = &mut *checker;
        let any = discriminate_any_type(types.program, checker, ty, node);

        // The type of a function expression does not know what the variable around it expects
        let contextual =
            if matches!(function_node.kind(), TsKind::FunctionExpression | TsKind::ArrowFunction) {
                get_contextual_type(checker, function_node)
            } else {
                None
            };
        let function_type =
            contextual.unwrap_or_else(|| checker.get_type_at_location(function_node));
        let signatures = get_call_signatures_of_type(checker, function_type);
        // An annotation that names the type of the value is on purpose
        if function.return_type().is_some() {
            for signature in &signatures {
                let declared = checker.get_return_type_of_signature(*signature);
                if ty == declared || is_type_flag_set(declared, any_or_unknown) {
                    return;
                }
                if function.is_async() {
                    let declared = checker.get_awaited_type(declared);
                    if checker.get_awaited_type(ty) == declared
                        || declared.is_some_and(|it| is_type_flag_set(it, any_or_unknown))
                    {
                        return;
                    }
                }
            }
        }

        if any == AnyType::Safe {
            let Some(signature) = call_signatures(checker, function_type).first() else { return };
            let receiver = checker.get_return_type_of_signature(*signature);
            let Some((sender, receiver)) =
                is_unsafe_assignment(checker, ty, receiver, Some(unparenthesized(returned)))
            else {
                return;
            };
            let sender = checker.type_text(sender);
            let receiver = checker.type_text(receiver);
            Some(format!(
                "Unsafe return of type `{sender}` from function with return type `{receiver}`."
            ))
        } else {
            // `unknown` accepts everything, the same goes for arrays and promises of it
            for signature in &signatures {
                let declared = checker.get_return_type_of_signature(*signature);
                let accepts = match any {
                    AnyType::Any => is_type_unknown_type(declared),
                    AnyType::AnyArray => is_type_unknown_array_type(checker, declared),
                    _ => checker.get_awaited_type(declared).is_some_and(is_type_unknown_type),
                };
                if accepts {
                    return;
                }
            }
            if any == AnyType::PromiseAny && !function.is_async() {
                return;
            }
            None
        }
        .ok_or(any)
    };
    let message = match message {
        Ok(message) => message,
        Err(any) => {
            let name = if is_intrinsic_error_type(constrained_type_of(types, returned)) {
                "error"
            } else {
                match any {
                    AnyType::Any => "`any`",
                    AnyType::PromiseAny => "`Promise<any>`",
                    _ => "`any[]`",
                }
            };
            if is_any_this(returned, ctx) {
                format!(
                    "Unsafe return of a value of type `{name}`. `this` is typed as `any`.\nYou can try to fix this by turning on the `noImplicitThis` compiler option, or adding a `this` parameter to the function."
                )
            } else {
                format!("Unsafe return of a value of type {name}.")
            }
        }
    };
    ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnsafeReturn>();
}
