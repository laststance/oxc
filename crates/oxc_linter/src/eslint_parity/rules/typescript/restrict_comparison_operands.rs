use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;
use oxc_type_aware::{
    TypeServices,
    ast::{Kind as TsKind, Node},
    checker::{LiteralValue, ObjectFlags, Signature, Type, TypeFlags},
    core::P,
};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ts_api_utils::{
            call_signatures, get_well_known_symbol_property_of_type, is_object_flag_set,
            is_object_type, is_rest_parameter, is_type_flag_set, is_type_reference,
            number_index_type, union_constituents,
        },
        type_utils::TypeText,
        typescript::{constrained_type_of, matches_type_or_base_type, unparenthesized},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct RestrictComparisonOperands;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `<`, `<=`, `>` and `>=` on objects that do not say how they turn into a number or
    /// text.
    ///
    /// ### Why is this bad?
    ///
    /// JavaScript turns such an object into `[object Object]` first, so the result says nothing
    /// about the values in it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// const a = { value: 1 };
    /// const b = { value: 2 };
    /// a < b;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// const a = { value: 1 };
    /// const b = { value: 2 };
    /// a.value < b.value;
    /// new Date(0) < new Date();
    /// ```
    RestrictComparisonOperands,
    typescript,
    nursery,
    types,
    version = "1.100.0",
    short_description = "Disallow using `<`, `<=`, `>`, and `>=` on objects that do not define how to convert to a primitive.",
);

impl Rule for RestrictComparisonOperands {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::BinaryExpression(it) = node.kind() else { return };
        if !it.operator.is_compare() {
            return;
        }
        let types = ctx.types();
        for operand in [&it.left, &it.right] {
            if is_valid_operand(types, types.type_of(operand), types.ts_expression(operand)) {
                continue;
            }
            let ty = constrained_type_of(types, operand);
            let ty = types.checker().type_text(ty);
            let operator = it.operator.as_str();
            let message = format!(
                "Invalid operand for a '{operator}' operation. Operands must each be a primitive or an object with a `valueOf()` or `[Symbol.toPrimitive]()` method returning a number, string, bigint, or boolean. Got `{ty}`."
            );
            let span = unparenthesized(operand).span();
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
        }
    }
}

const COMPARABLE: TypeFlags = TypeFlags::NumberLike
    .union(TypeFlags::BigIntLike)
    .union(TypeFlags::StringLike)
    .union(TypeFlags::BooleanLike);

fn is_valid_operand(types: &TypeServices, ty: P<Type>, node: P<Node>) -> bool {
    let ignored = COMPARABLE
        | TypeFlags::Any
        | TypeFlags::Unknown
        | TypeFlags::Never
        | TypeFlags::Null
        | TypeFlags::Undefined
        | TypeFlags::Void
        | TypeFlags::ESSymbolLike;
    if is_type_flag_set(ty, ignored) {
        return true;
    }
    if is_type_flag_set(ty, TypeFlags::Instantiable) {
        let constraint = types.checker().get_base_constraint_of_type(ty);
        return constraint.is_none_or(|constraint| is_valid_operand(types, constraint, node));
    }
    if ty.is_union() {
        return ty.types().iter().all(|part| is_valid_operand(types, *part, node));
    }
    ty.is_intersection()
        && ty
            .types()
            .iter()
            .any(|part| !is_object_type(*part) && is_valid_operand(types, *part, node))
        || is_supertype_of_number(types, ty)
        || has_comparable_coercion(types, ty, node)
}

/// Whether a number fits the type, for example `{}`. An instance of a class is no number.
fn is_supertype_of_number(types: &TypeServices, ty: P<Type>) -> bool {
    let is_class = matches_type_or_base_type(types, ty, &mut |candidate| {
        if !is_object_type(candidate) {
            return false;
        }
        let target = if is_type_reference(candidate) {
            candidate.target().unwrap_or(candidate)
        } else {
            candidate
        };
        is_object_flag_set(target, ObjectFlags::Class)
    });
    if is_class {
        return false;
    }
    let mut checker = types.checker();
    let number = checker.get_number_type();
    checker.is_type_assignable_to_exported(number, ty)
}

fn is_top_like_constraint(types: &TypeServices, constraint: P<Type>) -> bool {
    is_type_flag_set(constraint, TypeFlags::Unknown)
        || is_object_type(constraint) && is_supertype_of_number(types, constraint)
}

/// Whether the part is a type parameter that can stand for everything.
fn is_open_type_parameter(
    types: &TypeServices,
    part: P<Type>,
    constraint: Option<P<Type>>,
) -> bool {
    is_type_flag_set(part, TypeFlags::TypeParameter)
        && constraint.is_none_or(|constraint| is_top_like_constraint(types, constraint))
}

fn is_comparable_return(types: &TypeServices, ty: P<Type>) -> bool {
    if is_type_flag_set(ty, TypeFlags::Never) {
        return false;
    }
    union_constituents(&ty).iter().all(|part| {
        if is_type_flag_set(*part, COMPARABLE | TypeFlags::Any) {
            return true;
        }
        let constraint = types.checker().get_base_constraint_of_type(*part);
        if is_open_type_parameter(types, *part, constraint) {
            return true;
        }
        if let Some(constraint) = constraint
            && constraint != *part
        {
            return is_comparable_return(types, constraint);
        }
        part.is_intersection()
            && part.types().iter().any(|part| is_type_flag_set(*part, COMPARABLE))
    })
}

/// The type of the first argument that a function gets. A rest parameter can take none.
fn first_parameter_type(
    types: &TypeServices,
    signature: P<Signature>,
    node: P<Node>,
) -> Option<P<Type>> {
    let parameter = *signature.parameters().first()?;
    let mut checker = types.checker();
    let ty = checker.get_type_of_symbol_at_location(parameter, Some(node))?;
    if !is_rest_parameter(parameter) || is_type_flag_set(ty, TypeFlags::Any) {
        return Some(ty);
    }
    if ty.is_tuple_type() && checker.get_type_arguments(ty).is_empty() {
        return None;
    }
    match checker.get_property_of_type(ty, "0") {
        Some(first) => checker.get_type_of_symbol_at_location(first, Some(node)),
        None => number_index_type(&mut checker, ty),
    }
}

/// Whether a parameter takes `'number'`, which JavaScript passes when it compares.
fn accepts_number_hint(types: &TypeServices, ty: P<Type>) -> bool {
    let is_string = {
        let mut checker = types.checker();
        let string = checker.get_string_type();
        checker.is_type_assignable_to_exported(string, ty)
    };
    is_string
        || union_constituents(&ty).iter().any(|part| {
            if is_type_flag_set(*part, TypeFlags::StringLiteral)
                && matches!(part.as_literal_type().value(), Some(LiteralValue::String("number")))
            {
                return true;
            }
            let constraint = types.checker().get_base_constraint_of_type(*part);
            is_open_type_parameter(types, *part, constraint)
                || constraint.is_some_and(|constraint| {
                    constraint != *part && accepts_number_hint(types, constraint)
                })
        })
}

fn accepts_zero_arguments(signature: P<Signature>) -> bool {
    let Some(first) = signature.parameters().first() else { return true };
    first.value_declaration().is_some_and(|declaration| {
        declaration.kind() == TsKind::Parameter
            && (declaration.question_token().is_some()
                || declaration.initializer().is_some()
                || is_rest_parameter(*first))
    })
}

type FindSignature<'f> = &'f dyn Fn(&'static [P<Signature>]) -> Option<P<Signature>>;

fn is_callable_returning_primitive(
    types: &TypeServices,
    ty: P<Type>,
    find_signature: FindSignature<'_>,
) -> bool {
    union_constituents(&ty).iter().all(|part| {
        if is_type_flag_set(*part, TypeFlags::Any) {
            return true;
        }
        if part.is_intersection() {
            return part
                .types()
                .iter()
                .any(|part| is_callable_returning_primitive(types, *part, find_signature));
        }
        let signatures = call_signatures(&mut types.checker(), *part);
        find_signature(signatures).is_some_and(|signature| {
            let ty = types.checker().get_return_type_of_signature(signature);
            is_comparable_return(types, ty)
        })
    })
}

/// Whether `[Symbol.toPrimitive]` or `valueOf` turns the object into something to compare.
fn has_comparable_coercion(types: &TypeServices, ty: P<Type>, node: P<Node>) -> bool {
    let (to_primitive, defined, value_of) = {
        let mut checker = types.checker();
        let checker = &mut *checker;
        let undefined = checker.get_undefined_type();
        let to_primitive = get_well_known_symbol_property_of_type(checker, ty, "toPrimitive")
            .and_then(|symbol| checker.get_type_of_symbol_at_location(symbol, Some(node)))
            .unwrap_or(undefined);
        let value_of = checker
            .get_property_of_type(ty, "valueOf")
            .and_then(|symbol| checker.get_type_of_symbol_at_location(symbol, Some(node)))
            .unwrap_or(undefined);
        (to_primitive, checker.get_non_nullable_type(to_primitive), value_of)
    };
    let missing = TypeFlags::Never | TypeFlags::Null | TypeFlags::Undefined;
    if !is_type_flag_set(defined, missing)
        && !is_callable_returning_primitive(types, defined, &|signatures| {
            signatures.iter().copied().find(|signature| {
                first_parameter_type(types, *signature, node)
                    .is_none_or(|ty| accepts_number_hint(types, ty))
            })
        })
    {
        return false;
    }
    let can_be_missing = union_constituents(&to_primitive)
        .iter()
        .any(|part| is_type_flag_set(*part, TypeFlags::Undefined | TypeFlags::Null));
    !can_be_missing
        || is_callable_returning_primitive(types, value_of, &|signatures| {
            let accepting = signatures.iter().find(|signature| accepts_zero_arguments(**signature));
            accepting.or_else(|| signatures.first()).copied()
        })
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<RestrictComparisonOperands>();
}
