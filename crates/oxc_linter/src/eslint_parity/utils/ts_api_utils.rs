//! `ts-api-utils` 2 on the types of `tsrs`. typescript-eslint builds its typed rules on it.
//!
//! Function names follow the original, so a rule reads the same in both languages.

use std::borrow::Cow;

use oxc_ecmascript::StringToNumber;
use oxc_syntax::number::ToJsString;
use oxc_type_aware::{
    ast::{
        CheckFlags, INTERNAL_SYMBOL_NAME_PREFIX, Kind, ModifierFlags, Node, NodeFlags, Symbol,
        SymbolFlags, is_const_assertion,
    },
    checker::{Checker, LiteralValue, ObjectFlags, Signature, SignatureKind, Type, TypeFlags},
    compiler::Program,
    core::P,
};

use super::js_text::from_typescript;

pub fn union_constituents(ty: &P<Type>) -> &[P<Type>] {
    if ty.is_union() { ty.types() } else { std::slice::from_ref(ty) }
}

pub fn intersection_constituents(ty: &P<Type>) -> &[P<Type>] {
    if ty.is_intersection() { ty.types() } else { std::slice::from_ref(ty) }
}

/// Parts of a union or an intersection.
pub fn type_constituents(ty: &P<Type>) -> &[P<Type>] {
    if ty.is_union() || ty.is_intersection() { ty.types() } else { std::slice::from_ref(ty) }
}

/// Looks at this type only. `type_utils::is_type_flag_set` also looks at the parts of a union.
pub fn is_type_flag_set(ty: P<Type>, flags: TypeFlags) -> bool {
    ty.flags().intersects(flags)
}

pub fn is_symbol_flag_set(symbol: P<Symbol>, flags: SymbolFlags) -> bool {
    symbol.flags().intersects(flags)
}

pub fn is_type_parameter(ty: P<Type>) -> bool {
    ty.flags().intersects(TypeFlags::TypeParameter)
}

pub fn is_object_type(ty: P<Type>) -> bool {
    ty.flags().intersects(TypeFlags::Object)
}

pub fn is_object_flag_set(ty: P<Type>, flags: ObjectFlags) -> bool {
    ty.object_flags().intersects(flags)
}

pub fn is_type_reference(ty: P<Type>) -> bool {
    is_object_type(ty) && is_object_flag_set(ty, ObjectFlags::Reference)
}

/// The type of an expression that TypeScript could not resolve.
pub fn is_intrinsic_error_type(ty: P<Type>) -> bool {
    intrinsic_name(ty) == Some("error")
}

/// `type.intrinsicName`.
pub fn intrinsic_name(ty: P<Type>) -> Option<&'static str> {
    is_type_flag_set(ty, TypeFlags::Intrinsic).then(|| ty.as_intrinsic_type().intrinsic_name())
}

pub fn is_boolean_literal_type(ty: P<Type>) -> bool {
    is_type_flag_set(ty, TypeFlags::BooleanLiteral)
}

pub fn is_true_literal_type(checker: &Checker, ty: P<Type>) -> bool {
    is_boolean_literal_type(ty) && !is_false_literal_type(checker, ty)
}

pub fn is_false_literal_type(_checker: &Checker, ty: P<Type>) -> bool {
    is_boolean_literal_type(ty)
        && matches!(ty.as_literal_type().value(), Some(LiteralValue::Boolean(false)))
}

/// `type.getCallSignatures()`.
pub fn call_signatures(checker: &mut Checker, ty: P<Type>) -> &'static [P<Signature>] {
    checker.get_signatures_of_type(ty, SignatureKind::Call)
}

/// `type.getConstructSignatures()`.
pub fn construct_signatures(checker: &mut Checker, ty: P<Type>) -> &'static [P<Signature>] {
    checker.get_signatures_of_type(ty, SignatureKind::Construct)
}

/// Call signatures of every part of a union, and of the one part of an intersection that has any.
pub fn get_call_signatures_of_type(checker: &mut Checker, ty: P<Type>) -> Vec<P<Signature>> {
    if ty.is_union() {
        return ty
            .types()
            .iter()
            .flat_map(|part| get_call_signatures_of_type(checker, *part))
            .collect();
    }
    if ty.is_intersection() {
        let mut signatures = vec![];
        for part in ty.types() {
            let found = get_call_signatures_of_type(checker, *part);
            if !found.is_empty() {
                // Two callable parts have no common signature list
                if !signatures.is_empty() {
                    return vec![];
                }
                signatures = found;
            }
        }
        return signatures;
    }
    call_signatures(checker, ty).to_vec()
}

/// `type.getNumberIndexType()`.
pub fn number_index_type(checker: &mut Checker, ty: P<Type>) -> Option<P<Type>> {
    checker.get_number_index_type(ty)
}

/// `type.getProperties()` and `checker.getPropertiesOfType(type)`, as TypeScript 6 answers them.
///
/// Every rule that lists the properties of a type that can be a union calls this. The checker follows version 7,
/// which goes through the properties of the part with the fewest. Version 6 goes through those of the first part,
/// and then of the next ones as long as the parts have an index signature, as `string` has. A property counts if
/// all parts have it, and an object literal has every property as `undefined`. So `a ?? {}` has the properties of
/// `a` in version 6 only, and `string | {}` has the `toString` that `{}` does not declare.
pub fn get_properties(
    checker: &mut Checker,
    program: &Program,
    ty: P<Type>,
) -> Cow<'static, [P<Symbol>]> {
    let ty = checker.get_reduced_apparent_type(ty);
    if !ty.is_union() {
        return Cow::Borrowed(checker.get_properties_of_type(ty));
    }
    let mut properties: Vec<P<Symbol>> = vec![];
    for part in parts_in_order(program, ty) {
        for declared in checker.get_properties_of_type(part) {
            if !properties.iter().any(|it| it.name() == declared.name()) {
                properties.extend(checker.get_property_of_type(ty, declared.name()));
            }
        }
        if checker.get_index_infos_of_type_exported(part).is_empty() {
            break;
        }
    }
    Cow::Owned(properties)
}

/// `property.getDeclarations()?.[0]` for one of the `get_properties` of a type, as TypeScript 6 answers it.
///
/// `eslint-react/no-unused-props` calls it. The property of a union has the declarations of each part, one part
/// after the other. In `P | Q[]` both parts have a `toString`, and only the one of `P` is in the file.
pub fn first_declaration_of_property(
    checker: &mut Checker,
    program: &Program,
    ty: P<Type>,
    property: P<Symbol>,
) -> Option<P<Node>> {
    let ty = checker.get_reduced_apparent_type(ty);
    if !ty.is_union() {
        return property.declarations().first().copied();
    }
    parts_in_order(program, ty).into_iter().find_map(|part| {
        checker.get_property_of_type(part, property.name())?.declarations().first().copied()
    })
}

/// The parts of a union in the order of TypeScript 6.
///
/// It sorts them by the time at which it made them, and `null`, `string` and the like come first. The option
/// `stableTypeOrdering` gives it the order of version 7, which the checker has.
fn parts_in_order(program: &Program, union: P<Type>) -> Vec<P<Type>> {
    let mut parts = union.types().to_vec();
    if !program.options().stable_type_ordering.is_true() {
        parts.sort_by_key(|part| part.id().0);
    }
    parts
}

/// A property by the name that the checker uses inside, so a symbol such as `[Symbol.iterator]` is
/// found too.
pub fn get_property_of_type(checker: &mut Checker, ty: P<Type>, name: &str) -> Option<P<Symbol>> {
    if name.starts_with("__") || name.starts_with(INTERNAL_SYMBOL_NAME_PREFIX) {
        return checker.get_properties_of_type(ty).iter().copied().find(|it| it.name() == name);
    }
    checker.get_property_of_type(ty, name)
}

/// Finds `[Symbol.name]` in a type, for example `asyncIterator`.
pub fn get_well_known_symbol_property_of_type(
    checker: &mut Checker,
    ty: P<Type>,
    name: &str,
) -> Option<P<Symbol>> {
    let name = checker.get_property_name_for_known_symbol_name(name);
    checker.get_property_of_type(ty, &name)
}

/// Whether the type has a `then` method that takes a callback.
pub fn is_thenable_type(checker: &mut Checker, node: P<Node>, ty: P<Type>) -> bool {
    let ty = checker.get_apparent_type(ty);
    for constituent in union_constituents(&ty) {
        let Some(then) = checker.get_property_of_type(*constituent, "then") else { continue };
        let Some(then_type) = checker.get_type_of_symbol_at_location(then, Some(node)) else {
            continue;
        };
        for part in union_constituents(&then_type) {
            for signature in call_signatures(checker, *part) {
                if let Some(parameter) = signature.parameters().first()
                    && is_callback(checker, *parameter, node)
                {
                    return true;
                }
            }
        }
    }
    false
}

fn is_callback(checker: &mut Checker, parameter: P<Symbol>, node: P<Node>) -> bool {
    let Some(ty) = checker.get_type_of_symbol_at_location(parameter, Some(node)) else {
        return false;
    };
    let mut ty = checker.get_apparent_type(ty);
    if is_rest_parameter(parameter) {
        let Some(element) = number_index_type(checker, ty) else { return false };
        ty = element;
    }
    union_constituents(&ty).iter().any(|part| !call_signatures(checker, *part).is_empty())
}

/// `param.valueDeclaration.dotDotDotToken`.
pub fn is_rest_parameter(parameter: P<Symbol>) -> bool {
    parameter.value_declaration().is_some_and(|declaration| {
        declaration.kind() == Kind::Parameter
            && declaration.as_parameter_declaration().dot_dot_dot_token().is_some()
    })
}

pub fn is_falsy_type(checker: &Checker, ty: P<Type>) -> bool {
    if is_type_flag_set(ty, TypeFlags::Undefined | TypeFlags::Null | TypeFlags::Void) {
        return true;
    }
    if is_literal(ty) {
        return match ty.as_literal_type().value() {
            Some(LiteralValue::String(text)) => text.is_empty(),
            Some(LiteralValue::Number(number)) => number.0 == 0.0 || number.0.is_nan(),
            // TypeScript in Go leaves the digits of zero empty
            Some(LiteralValue::BigInt(number)) => matches!(number.base10_value, "" | "0"),
            _ => false,
        };
    }
    is_false_literal_type(checker, ty)
}

/// `type.isLiteral()`.
pub fn is_literal(ty: P<Type>) -> bool {
    is_type_flag_set(
        ty,
        TypeFlags::StringLiteral | TypeFlags::NumberLiteral | TypeFlags::BigIntLiteral,
    )
}

/// `String(+name) === name`, which also holds for `NaN` and `-1.5`.
pub fn is_numeric_property_name(name: &str) -> bool {
    name.string_to_number().to_js_string() == name
}

/// Whether writing `name` on a value of this type is an error.
///
/// @param `program` - The program of the checker, for its options.
pub fn is_property_readonly_in_type(
    checker: &mut Checker,
    program: &Program,
    ty: P<Type>,
    name: &str,
) -> bool {
    let mut seen_property = false;
    let mut seen_readonly_signature = false;
    for part in union_constituents(&ty) {
        if checker.get_property_of_type(*part, name).is_none() {
            let (string, number) = (checker.get_string_type(), checker.get_number_type());
            let by_number = is_numeric_property_name(name)
                .then(|| checker.get_index_info_of_type_exported(*part, number))
                .flatten();
            let index =
                by_number.or_else(|| checker.get_index_info_of_type_exported(*part, string));
            if index.is_some_and(|index| index.is_readonly()) {
                if seen_property {
                    return true;
                }
                seen_readonly_signature = true;
            }
        } else if seen_readonly_signature
            || is_readonly_property_intersection(checker, program, *part, name)
        {
            return true;
        } else {
            seen_property = true;
        }
    }
    false
}

fn is_readonly_property_intersection(
    checker: &mut Checker,
    program: &Program,
    ty: P<Type>,
    name: &str,
) -> bool {
    intersection_constituents(&ty).iter().any(|part| {
        let Some(property) = checker.get_property_of_type(*part, name) else { return false };
        // `Readonly<T>` has the properties of an array if `T` extends one, and those have no flag
        if is_symbol_flag_set(property, SymbolFlags::Transient)
            && let Some(is_readonly) = is_readonly_by_mapped_type(*part)
        {
            return is_readonly;
        }
        // The checker knows modifiers from mapped types and tuples too. The declaration still counts after a
        // spread, as in `{ ...({ a: 1 } as const) }`, where the checker drops the modifier
        checker.is_readonly_symbol_exported(property)
            || is_symbol_flag_set(property, SymbolFlags::ValueModule)
            || symbol_has_readonly_declaration(checker, program, property)
    })
}

/// What `readonly` or `-readonly` in `{ readonly [K in keyof T]: T[K] }` says about every property.
fn is_readonly_by_mapped_type(ty: P<Type>) -> Option<bool> {
    let declaration = ty.symbol()?.declarations().first()?;
    if declaration.kind() != Kind::MappedType {
        return None;
    }
    let token = declaration.as_mapped_type_node().readonly_token?;
    Some(token.kind() != Kind::MinusToken)
}

/// `isInConstContext`, whether TypeScript reads a property of an object literal as `readonly`.
///
/// For an argument, the original does not look at the parameter. It takes one property of its type, by
/// the index of the argument. In `useState({ name: '' })` the type is `S | (() => S)`, and a function has
/// a `name` that is `readonly`. So every property of that object counts as `readonly`.
///
/// @param `property` - Its declaration. A value without properties, such as `-1`, never gets here.
fn is_in_const_context(checker: &mut Checker, program: &Program, property: P<Node>) -> bool {
    let mut current = property;
    while let Some(parent) = current.parent() {
        current = match parent.kind() {
            Kind::ArrayLiteralExpression
            | Kind::ObjectLiteralExpression
            | Kind::ParenthesizedExpression
            | Kind::PropertyAssignment => parent,
            Kind::AsExpression | Kind::TypeAssertionExpression => {
                return is_const_assertion(parent);
            }
            Kind::CallExpression => {
                let arguments = parent.arguments();
                let Some(index) = arguments.iter().position(|it| *it == current) else {
                    return false;
                };
                let signature = checker.get_resolved_signature_exported(parent);
                let is_transient =
                    |symbol: &P<Symbol>| is_symbol_flag_set(*symbol, SymbolFlags::Transient);
                let parameter = signature.parameters().get(index).copied().filter(is_transient);
                let Some(parameter) = parameter else { return false };
                let ty = checker.get_type_of_symbol(parameter);
                // A union has the properties of its first part that all others have too. TypeScript 6
                // sorts the type of the argument in front of `() => S`, and version 7 often behind it.
                // This option gives version 6 the order of version 7.
                let is_same_order = program.options().stable_type_ordering.is_true();
                let names: Vec<String> = union_constituents(&ty)
                    .iter()
                    .map(|part| checker.get_properties_of_type(*part))
                    .find(|properties| is_same_order || !properties.is_empty())
                    .map_or_default(|properties| {
                        properties.iter().map(|it| it.name().to_string()).collect()
                    });
                let mut properties =
                    names.iter().filter_map(|name| checker.get_property_of_type(ty, name));
                let property = properties.nth(index);
                return property
                    .filter(is_transient)
                    .is_some_and(|it| it.check_flags().intersects(CheckFlags::Readonly));
            }
            _ => return false,
        };
    }
    false
}

fn symbol_has_readonly_declaration(
    checker: &mut Checker,
    program: &Program,
    symbol: P<Symbol>,
) -> bool {
    symbol.declarations().iter().any(|declaration| match declaration.kind() {
        Kind::EnumMember => true,
        Kind::VariableDeclaration => {
            declaration.parent().is_some_and(|list| list.flags().intersects(NodeFlags::Const))
        }
        Kind::PropertyAssignment | Kind::ShorthandPropertyAssignment => {
            is_in_const_context(checker, program, *declaration)
        }
        _ => declaration.modifier_flags().intersects(ModifierFlags::Readonly),
    })
}

/// `type.value.toString()` of a string or number literal.
pub fn literal_text(ty: P<Type>) -> Option<String> {
    if !is_type_flag_set(ty, TypeFlags::StringLiteral | TypeFlags::NumberLiteral) {
        return None;
    }
    match ty.as_literal_type().value()? {
        LiteralValue::String(text) => Some(from_typescript(text).into_owned()),
        LiteralValue::Number(number) => Some(number.0.to_js_string()),
        _ => None,
    }
}
