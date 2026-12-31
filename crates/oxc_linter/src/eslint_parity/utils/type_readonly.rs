//! `isTypeReadonly` of `@typescript-eslint/type-utils`.

use rustc_hash::FxHashSet;

use oxc_type_aware::{
    TypeServices,
    ast::{INTERNAL_SYMBOL_NAME_PREFIX, Kind, Node, Symbol},
    checker::{Type, TypeFlags},
    core::P,
};

use super::{
    ts_api_utils::{call_signatures, is_object_type, is_type_flag_set},
    type_utils::{
        TypeOrValueSpecifier, alias_matches_some_specifier, is_property_readonly_in_type,
        is_symbol_from_default_library, type_matches_some_specifier,
    },
};

/// Whether no code can change a value of the type, at any depth.
///
/// @param `allow` - Types that count as read only.
/// @param `treat_methods_as_readonly` - Whether a method may be replaced.
pub fn is_type_readonly(
    types: &TypeServices,
    ty: P<Type>,
    allow: &[TypeOrValueSpecifier],
    treat_methods_as_readonly: bool,
) -> bool {
    let mut check = Check { types, allow, treat_methods_as_readonly, seen: FxHashSet::default() };
    check.is_readonly(ty)
}

struct Check<'c> {
    types: &'c TypeServices,
    allow: &'c [TypeOrValueSpecifier],
    treat_methods_as_readonly: bool,
    /// A type that comes again is as good as the rest.
    seen: FxHashSet<P<Type>>,
}

impl Check<'_> {
    fn are_all_readonly(&mut self, types: &[P<Type>]) -> bool {
        types.iter().all(|part| self.seen.contains(part) || self.is_readonly(*part))
    }

    fn is_array_or_tuple(&self, ty: P<Type>) -> bool {
        ty.is_tuple_type() || self.types.checker().is_array_type(ty)
    }

    fn is_readonly(&mut self, ty: P<Type>) -> bool {
        self.seen.insert(ty);
        if alias_matches_some_specifier(self.types, ty, self.allow)
            || type_matches_some_specifier(self.types, ty, self.allow)
        {
            return true;
        }
        if ty.is_union() {
            return self.are_all_readonly(ty.types());
        }
        if ty.is_intersection() {
            // An array always has methods that change it, so its parts count one by one
            if ty.types().iter().any(|part| self.is_array_or_tuple(*part)) {
                return self.are_all_readonly(ty.types());
            }
            return self.is_object_readonly(ty);
        }
        if is_type_flag_set(ty, TypeFlags::Conditional) {
            let branches = self.branches(ty);
            return self.are_all_readonly(&branches);
        }
        if !is_object_type(ty) {
            return true;
        }
        let is_function = {
            let mut checker = self.types.checker();
            !call_signatures(&mut checker, ty).is_empty()
                && checker.get_properties_of_type(ty).is_empty()
        };
        if is_function {
            return true;
        }
        if self.is_array_or_tuple(ty) {
            return self.is_array_readonly(ty);
        }
        self.is_object_readonly(ty)
    }

    /// Both results of a conditional type, as they are written.
    fn branches(&self, ty: P<Type>) -> Vec<P<Type>> {
        let root = ty.as_conditional_type().root();
        let Some(node) = root.and_then(|root| root.node()) else { return vec![] };
        let node = node.as_conditional_type_node();
        let mut checker = self.types.checker();
        [node.true_type, node.false_type].map(|it| checker.get_type_from_type_node(it)).to_vec()
    }

    fn is_array_readonly(&mut self, ty: P<Type>) -> bool {
        let is_mutable = if ty.is_tuple_type() {
            !ty.target().is_some_and(|target| target.as_tuple_type().is_readonly())
        } else {
            ty.symbol().is_some_and(|symbol| symbol.name() == "Array")
        };
        if is_mutable {
            return false;
        }
        let elements = self.types.checker().get_type_arguments(ty);
        elements.iter().all(|element| self.is_readonly(*element))
    }

    fn is_object_readonly(&mut self, ty: P<Type>) -> bool {
        let properties = self.types.checker().get_properties_of_type(ty);
        // All of these before the values, which take longer
        for property in properties {
            let is_ignored_method = self.treat_methods_as_readonly
                && [property.value_declaration(), property.declarations().last().copied()]
                    .into_iter()
                    .flatten()
                    .any(is_method);
            if !is_ignored_method
                && !is_property_readonly_in_type(
                    &mut self.types.checker(),
                    self.types.program,
                    ty,
                    *property,
                )
                && !is_private_name(*property)
            {
                return false;
            }
        }
        for property in properties {
            if is_private_name(*property) || self.is_unscopables(*property) {
                continue;
            }
            let property = self.types.checker().get_type_of_symbol(*property);
            if !self.seen.contains(&property) && !self.is_readonly(property) {
                return false;
            }
        }
        let keys = {
            let checker = self.types.checker();
            [checker.get_string_type(), checker.get_number_type()]
        };
        keys.into_iter().all(|key| {
            let index = self.types.checker().get_index_info_of_type_exported(ty, key);
            index.is_none_or(|index| {
                let value = index.value_type();
                index.is_readonly() && (self.seen.contains(&value) || self.is_readonly(value))
            })
        })
    }

    /// The library declares this object of `Array` without `readonly`.
    fn is_unscopables(&self, property: P<Symbol>) -> bool {
        property
            .name()
            .strip_prefix(INTERNAL_SYMBOL_NAME_PREFIX)
            .is_some_and(|name| name.starts_with("@unscopables@"))
            && is_symbol_from_default_library(self.types.program, Some(property))
    }
}

fn is_private_name(property: P<Symbol>) -> bool {
    property
        .value_declaration()
        .and_then(|declaration| declaration.name())
        .is_some_and(|name| name.kind() == Kind::PrivateIdentifier)
}

/// Whether TypeScript takes the declaration for a method, such as `a.b = function () {}`.
fn is_method(declaration: P<Node>) -> bool {
    let is_function =
        |node: P<Node>| matches!(node.kind(), Kind::FunctionExpression | Kind::ArrowFunction);
    let is_binary = |node: &P<Node>| node.kind() == Kind::BinaryExpression;
    if matches!(declaration.kind(), Kind::MethodDeclaration | Kind::MethodSignature) {
        return true;
    }
    let assignment =
        Some(declaration).filter(is_binary).or_else(|| declaration.parent().filter(is_binary));
    let Some(assignment) = assignment.map(|it| it.as_binary_expression()) else { return false };
    let (left, right) = (assignment.left, assignment.right());
    if assignment.operator_token.kind() != Kind::EqualsToken
        || !matches!(left.kind(), Kind::PropertyAccessExpression | Kind::ElementAccessExpression)
        || left
            .expression()
            .is_none_or(|object| object.kind() == Kind::ThisKeyword || is_common_js_exports(object))
    {
        return false;
    }
    if is_function(right) {
        return true;
    }
    // `a.b = a.b || function () {}`
    is_binary(&right) && {
        let right = right.as_binary_expression();
        matches!(right.operator_token.kind(), Kind::BarBarToken | Kind::QuestionQuestionToken)
            && is_same_name(left, right.left)
            && is_function(right.right())
    }
}

/// `exports` or `module.exports`.
fn is_common_js_exports(node: P<Node>) -> bool {
    match node.kind() {
        Kind::Identifier => node.text() == "exports",
        Kind::PropertyAccessExpression => {
            node.name().is_some_and(|name| name.text() == "exports")
                && node.expression().is_some_and(|object| {
                    object.kind() == Kind::Identifier && object.text() == "module"
                })
        }
        _ => false,
    }
}

fn is_same_name(a: P<Node>, b: P<Node>) -> bool {
    match (a.kind(), b.kind()) {
        (Kind::Identifier, Kind::Identifier) => a.text() == b.text(),
        (Kind::PropertyAccessExpression, Kind::PropertyAccessExpression) => {
            a.name().map(|name| name.text()) == b.name().map(|name| name.text())
                && a.expression().zip(b.expression()).is_some_and(|(a, b)| is_same_name(a, b))
        }
        _ => false,
    }
}
