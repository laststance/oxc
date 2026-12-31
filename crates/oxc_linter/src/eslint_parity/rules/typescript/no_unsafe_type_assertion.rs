use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;
use oxc_type_aware::{
    checker::{ObjectFlags, Type},
    core::P,
};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ts_api_utils::{
            is_intrinsic_error_type, is_object_flag_set, is_object_type, is_type_parameter,
        },
        type_utils::{TypeText, is_type_any_type, is_type_unknown_type, is_unsafe_assignment},
        typescript::unparenthesized,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUnsafeTypeAssertion;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows casts to a type that does not have every value of the old one.
    ///
    /// ### Why is this bad?
    ///
    /// Nothing checks that the value fits the new type.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// function read(value: string | number) {
    ///   return (value as string).length;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// function read(value: string | number) {
    ///   return typeof value === 'string' ? value.length : 0;
    /// }
    /// ```
    NoUnsafeTypeAssertion,
    typescript,
    suspicious,
    types,
    version = "1.100.0",
    short_description = "Disallow type assertions that narrow a type.",
);

impl Rule for NoUnsafeTypeAssertion {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let expression = match node.kind() {
            AstKind::TSAsExpression(it) => &it.expression,
            AstKind::TSTypeAssertion(it) => &it.expression,
            _ => return,
        };
        let types = ctx.types();
        let Some(asserted) = types.ts_node(node.kind()).type_node() else { return };
        let ty = types.type_of(expression);
        let mut checker = types.checker();
        let asserted = checker.get_type_at_location(asserted);
        if ty == asserted {
            return;
        }
        let report = |message: String| {
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(node.kind().span()));
        };
        let to_any = |name: &str| {
            format!(
                "Unsafe assertion to {name} detected: consider using a more specific type to ensure safety."
            )
        };
        let any_name =
            |ty: P<Type>| if is_intrinsic_error_type(ty) { "error typed" } else { "`any`" };
        if is_type_any_type(asserted) && is_type_unknown_type(ty) {
            return report(to_any("`any`"));
        }
        let sender = Some(unparenthesized(expression));
        if let Some((sender, _)) = is_unsafe_assignment(&mut checker, ty, asserted, sender) {
            return report(format!(
                "Unsafe assertion from {} detected: consider using type guards or a safer assertion.",
                any_name(sender)
            ));
        }
        if let Some((sender, _)) = is_unsafe_assignment(&mut checker, asserted, ty, None) {
            return report(to_any(any_name(sender)));
        }

        // An object literal may only have known properties, which does not matter here
        let is_object_literal =
            is_object_type(ty) && is_object_flag_set(ty, ObjectFlags::ObjectLiteral);
        let widened = if is_object_literal { checker.get_widened_type_exported(ty) } else { ty };
        if checker.is_type_assignable_to_exported(widened, asserted) {
            return;
        }
        let name = checker.type_text(asserted);
        if is_type_parameter(asserted) {
            let Some(constraint) = checker.get_base_constraint_of_type(asserted) else {
                return report(format!(
                    "Unsafe type assertion: '{name}' could be instantiated with an arbitrary type which could be unrelated to the original type."
                ));
            };
            if checker.is_type_assignable_to_exported(widened, constraint) {
                return report(format!(
                    "Unsafe type assertion: the original type is assignable to the constraint of type '{name}', but '{name}' could be instantiated with a different subtype of its constraint."
                ));
            }
        }
        report(format!(
            "Unsafe type assertion: type '{name}' is more narrow than the original type."
        ));
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnsafeTypeAssertion>();
}
