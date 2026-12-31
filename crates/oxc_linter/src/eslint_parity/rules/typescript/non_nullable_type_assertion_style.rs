use oxc_ast::{
    AstKind,
    ast::{TSType, TSTypeName},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;
use oxc_type_aware::{
    checker::{Checker, Type, TypeFlags},
    core::P,
};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ts_api_utils::{is_type_flag_set, union_constituents},
        typescript::{OperatorPrecedence, get_operator_precedence_for_node, unparenthesized},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NonNullableTypeAssertionStyle;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires `value!` instead of `value as Type`, if the cast only takes away `null` and
    /// `undefined`.
    ///
    /// ### Why is this bad?
    ///
    /// The cast says the type once more, and a reader has to compare both to see what it does.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// declare const name: string | undefined;
    /// const known = name as string;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// declare const name: string | undefined;
    /// const known = name!;
    /// ```
    NonNullableTypeAssertionStyle,
    typescript,
    restriction,
    fix,
    types,
    version = "1.100.0",
    short_description = "Enforce non-null assertions over explicit type assertions.",
);

impl Rule for NonNullableTypeAssertionStyle {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let (expression, ty) = match node.kind() {
            AstKind::TSAsExpression(it) => (&it.expression, &it.type_annotation),
            AstKind::TSTypeAssertion(it) => (&it.expression, &it.type_annotation),
            _ => return,
        };
        let is_const = matches!(ty.without_parenthesized(), TSType::TSTypeReference(it)
            if matches!(&it.type_name, TSTypeName::IdentifierReference(name) if name.name == "const"));
        if is_const {
            return;
        }
        let types = ctx.types();
        let original = types.type_of(expression);
        if is_loose(original) {
            return;
        }
        let Some(asserted) = types.ts_node(node.kind()).type_node() else { return };
        let asserted = types.checker().get_type_at_location(asserted);
        if is_loose(asserted) || !is_same_without_nullish(&mut types.checker(), asserted, original)
        {
            return;
        }
        let expression = unparenthesized(expression);
        let code = ctx.source_range(expression.span());
        let precedence = get_operator_precedence_for_node(AstKind::from_expression(expression));
        let code = if precedence > OperatorPrecedence::Unary {
            format!("{code}!")
        } else {
            format!("({code})!")
        };
        let span = node.kind().span();
        let message =
            "Use a ! assertion to more succinctly remove null and undefined from the type.";
        ctx.diagnostic_with_fix(OxcDiagnostic::warn(message).with_label(span), |fixer| {
            fixer.replace(span, code)
        });
    }
}

fn is_loose(ty: P<Type>) -> bool {
    is_type_flag_set(ty, TypeFlags::Any | TypeFlags::Unknown)
}

fn is_nullish(ty: P<Type>) -> bool {
    is_type_flag_set(ty, TypeFlags::Null | TypeFlags::Undefined)
}

fn can_be_nullish(checker: &mut Checker, ty: P<Type>) -> bool {
    if is_type_flag_set(ty, TypeFlags::TypeParameter) {
        let constraint = checker.get_base_constraint_of_type(ty);
        return constraint.is_none_or(|constraint| can_be_nullish(checker, constraint));
    }
    if ty.is_union() {
        return ty.types().iter().any(|part| can_be_nullish(checker, *part));
    }
    is_nullish(ty)
}

fn is_same_without_nullish(checker: &mut Checker, asserted: P<Type>, original: P<Type>) -> bool {
    let (asserted, original) = (union_constituents(&asserted), union_constituents(&original));
    let kept: Vec<P<Type>> = original.iter().copied().filter(|ty| !is_nullish(*ty)).collect();
    kept.len() < original.len()
        && asserted.iter().all(|ty| kept.contains(ty) && !can_be_nullish(checker, *ty))
        && kept.iter().all(|ty| asserted.contains(ty))
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NonNullableTypeAssertionStyle>();
}
