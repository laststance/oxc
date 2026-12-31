use oxc_ast::{AstKind, ast::*};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;
use oxc_type_aware::{
    checker::{Checker, ElementFlags, Type},
    core::P,
};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ts_api_utils::is_intrinsic_error_type,
        type_utils::{TypeText, is_type_any_array_type, is_type_any_type, is_unsafe_assignment},
        typescript::unparenthesized,
        typescript_function_signature::FunctionSignature,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUnsafeArgument;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows passing a value of type `any` to a function that expects another type. It also
    /// checks spread arguments and type arguments such as `Set<any>`.
    ///
    /// ### Why is this bad?
    ///
    /// The function trusts the types of its parameters. With `any` it can get a value that it was
    /// never written for, and TypeScript stays silent.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// declare function foo(arg1: string, arg2: number): void;
    /// foo('a', 1 as any);
    /// foo(...([] as any[]));
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// declare function foo(arg1: string, arg2: number): void;
    /// foo('a', 1);
    ///
    /// // `unknown` accepts every value
    /// declare function log(value: unknown): void;
    /// log(1 as any);
    /// ```
    NoUnsafeArgument,
    typescript,
    pedantic,
    types,
    version = "1.100.0",
    short_description = "Disallow calling a function with a value with type `any`.",
);

impl Rule for NoUnsafeArgument {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::CallExpression(it) => {
                check(node.kind(), &it.callee, it.arguments.iter(), false, ctx);
            }
            AstKind::NewExpression(it) => {
                check(node.kind(), &it.callee, it.arguments.iter(), false, ctx);
            }
            AstKind::TaggedTemplateExpression(it) => {
                // The strings of the template go to the first parameter
                check(node.kind(), &it.tag, it.quasi.expressions.iter(), true, ctx);
            }
            _ => {}
        }
    }
}

/// An argument of a call, or an expression in a tagged template.
trait Passed<'a> {
    fn spread(&'a self) -> Option<&'a SpreadElement<'a>>;
    fn value(&'a self) -> &'a Expression<'a>;
}

impl<'a> Passed<'a> for Argument<'a> {
    fn spread(&'a self) -> Option<&'a SpreadElement<'a>> {
        if let Self::SpreadElement(it) = self { Some(it) } else { None }
    }

    fn value(&'a self) -> &'a Expression<'a> {
        self.to_expression()
    }
}

impl<'a> Passed<'a> for Expression<'a> {
    fn spread(&'a self) -> Option<&'a SpreadElement<'a>> {
        None
    }

    fn value(&'a self) -> &'a Expression<'a> {
        self
    }
}

fn check<'a, T: Passed<'a> + 'a>(
    node: AstKind<'a>,
    callee: &'a Expression<'a>,
    arguments: impl ExactSizeIterator<Item = &'a T>,
    is_template: bool,
    ctx: &LintContext<'a>,
) {
    let types = ctx.types();
    // `no-unsafe-call` reports a callee of type `any`
    if arguments.len() == 0 || is_type_any_type(types.type_of(callee)) {
        return;
    }
    let ts_node = types.ts_node(node);
    let mut signature = FunctionSignature::new(&mut types.checker(), ts_node);
    if is_template {
        signature.next_parameter_type();
    }
    for argument in arguments {
        let Some(spread) = argument.spread() else {
            let Some(parameter) = signature.next_parameter_type() else { continue };
            let value = unparenthesized(argument.value());
            let ty = types.type_of(value);
            let mut checker = types.checker();
            if is_unsafe_assignment(&mut checker, ty, parameter, Some(value)).is_some() {
                let message = format!(
                    "Unsafe argument of type {} assigned to a parameter of type {}.",
                    describe_type(&mut checker, ty),
                    describe_type(&mut checker, parameter),
                );
                ctx.diagnostic(OxcDiagnostic::warn(message).with_label(value.span()));
            }
            continue;
        };
        let report = |message: String| {
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(spread.span));
        };
        let ty = types.type_of(&spread.argument);
        let mut checker = types.checker();
        let checker = &mut *checker;
        if is_type_any_type(ty) {
            let name = describe_type(checker, ty);
            report(format!("Unsafe spread of an {name} type."));
        } else if is_type_any_array_type(checker, ty) {
            let name = if is_intrinsic_error_type(checker.get_type_arguments(ty)[0]) {
                "error".to_string()
            } else {
                describe_type(checker, ty)
            };
            report(format!("Unsafe spread of an {name} array type."));
        } else if ty.is_tuple_type() {
            for element in checker.get_type_arguments(ty) {
                let Some(parameter) = signature.next_parameter_type() else { continue };
                if is_unsafe_assignment(checker, *element, parameter, None).is_none() {
                    continue;
                }
                let name = if is_intrinsic_error_type(*element) {
                    "error typed".to_string()
                } else {
                    format!("of type `{}`", checker.type_text(*element))
                };
                let parameter = describe_type(checker, parameter);
                report(format!(
                    "Unsafe spread of a tuple type. The argument is {name} and is assigned to a parameter of type {parameter}."
                ));
            }
            // After an open end every argument goes to the rest parameter
            let is_open = ty.target().is_some_and(|target| {
                target.as_tuple_type().combined_flags().intersects(ElementFlags::Variable)
            });
            if is_open {
                signature.consume_remaining_arguments();
            }
        }
    }
}

fn describe_type(checker: &mut Checker, ty: P<Type>) -> String {
    if is_intrinsic_error_type(ty) {
        "error typed".to_string()
    } else {
        format!("`{}`", checker.type_text(ty))
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnsafeArgument>();
}
