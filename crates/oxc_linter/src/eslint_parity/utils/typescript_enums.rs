//! `src/rules/enum-utils/shared.ts` of `@typescript-eslint/eslint-plugin`.

use cow_utils::CowUtils;

use oxc_type_aware::{
    ast::{Kind, SymbolFlags},
    checker::{Checker, LiteralValue, Type, TypeFlags},
    core::P,
    scanner,
};

use super::{
    js_text::from_typescript,
    static_value::Value,
    ts_api_utils::{is_symbol_flag_set, is_type_flag_set, union_constituents},
    type_utils::{is_number_like, is_string_like},
};
/// The type of the whole enum for the type of one member.
fn base_enum_type(checker: &mut Checker, ty: P<Type>) -> P<Type> {
    let member = ty.symbol().filter(|it| is_symbol_flag_set(*it, SymbolFlags::EnumMember));
    let declaration = member
        .and_then(|member| member.value_declaration())
        .and_then(|declaration| declaration.parent());
    declaration.map_or(ty, |declaration| checker.get_type_at_location(declaration))
}

/// Parts of the type that are enum members.
pub fn enum_literals(ty: P<Type>) -> Vec<P<Type>> {
    union_constituents(&ty)
        .iter()
        .copied()
        .filter(|part| is_type_flag_set(*part, TypeFlags::EnumLiteral))
        .collect()
}

/// The enums that the type has members of.
pub fn enum_types(checker: &mut Checker, ty: P<Type>) -> Vec<P<Type>> {
    enum_literals(ty).into_iter().map(|part| base_enum_type(checker, part)).collect()
}

/// `TypeFlags::Number` or `TypeFlags::String` for a member of an enum.
pub fn enum_value_type(ty: P<Type>) -> Option<TypeFlags> {
    if !is_type_flag_set(ty, TypeFlags::EnumLike) {
        return None;
    }
    let is_number = is_type_flag_set(ty, TypeFlags::NumberLiteral);
    Some(if is_number { TypeFlags::Number } else { TypeFlags::String })
}

/// Whether the code compares a member of an enum with a plain number or text.
pub fn is_mismatched_enum_comparison(checker: &mut Checker, left: P<Type>, right: P<Type>) -> bool {
    let left_enums = enum_types(checker, left);
    let right_enums = enum_types(checker, right);
    if left_enums.is_empty() && right_enums.is_empty()
        || left_enums.iter().any(|ty| right_enums.contains(ty))
    {
        return false;
    }
    let (left_parts, right_parts) = (union_constituents(&left), union_constituents(&right));
    if left_parts.iter().any(|part| right_parts.contains(part)) {
        return false;
    }
    let is_violated = |parts: &[P<Type>], other: P<Type>| {
        let has = |flags| parts.iter().any(|part| enum_value_type(*part) == Some(flags));
        has(TypeFlags::Number) && is_number_like(other)
            || has(TypeFlags::String) && is_string_like(other)
    };
    is_violated(left_parts, right) || is_violated(right_parts, left)
}

/// Code for the member that has this value, such as `Fruit.Apple`.
pub fn enum_key_for_literal(literals: &[P<Type>], value: &Value) -> Option<String> {
    literals.iter().find_map(|literal| {
        let is_same = match (literal.as_literal_type().value()?, value) {
            (LiteralValue::String(text), Value::String(other)) => from_typescript(text) == *other,
            #[expect(clippy::float_cmp, reason = "this is JavaScript `===`")]
            (LiteralValue::Number(number), Value::Number(other)) => number.0 == *other,
            _ => false,
        };
        if !is_same {
            return None;
        }
        let member = literal.symbol()?.value_declaration()?;
        let enum_name = member.parent()?.name()?.text();
        let name = member.name()?;
        match name.kind() {
            Kind::Identifier => Some(format!("{enum_name}.{}", name.text())),
            Kind::StringLiteral => Some(format!(
                "{enum_name}['{}']",
                from_typescript(name.text()).cow_replace('\'', "\\'")
            )),
            Kind::ComputedPropertyName => {
                let name = scanner::get_text_of_node(name.expression()?);
                Some(format!("{enum_name}[{name}]"))
            }
            _ => None,
        }
    })
}
