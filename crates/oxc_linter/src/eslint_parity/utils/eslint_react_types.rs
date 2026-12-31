//! Parts of `@eslint-react/core` that read types.

use cow_utils::CowUtils;

use oxc_ast::ast::JSXSpreadAttribute;
use oxc_diagnostics::OxcDiagnostic;
use oxc_type_aware::{
    ast::{self, Kind, Symbol},
    checker::{Checker, LiteralValue, Type, TypeFlags},
    core::P,
};

use crate::context::LintContext;

use super::{
    ts_api_utils::{is_type_flag_set, literal_text, union_constituents},
    typescript::constrained_type_of,
};

/// Which types of a prop React itself passes on.
pub struct ImplicitProp {
    pub name: &'static str,
    /// Gets the name of the prop with its types and namespaces, in lower case.
    pub is_allowed_prop: fn(&str) -> bool,
    /// Gets the same for the type of the prop.
    pub is_allowed_type: fn(&str) -> bool,
    pub message: &'static str,
}

/// `createImplicitPropListener`. `no-implicit-children`, `no-implicit-key` and `no-implicit-ref`
/// call it for every `{...props}`.
pub fn check_implicit_prop<'a>(
    node: &'a JSXSpreadAttribute<'a>,
    prop: &ImplicitProp,
    ctx: &LintContext<'a>,
) {
    let types = ctx.types();
    let ty = constrained_type_of(types, &node.argument);
    for part in union_constituents(&ty) {
        let is_allowed = {
            let mut checker = types.checker();
            let Some(symbol) = checker.get_property_of_type(*part, prop.name) else { continue };
            (prop.is_allowed_prop)(&fully_qualified_name(&mut checker, symbol)) || {
                let ty = checker.get_type_of_symbol(symbol);
                ty.alias().and_then(|alias| alias.symbol()).or_else(|| ty.symbol()).is_some_and(
                    |symbol| (prop.is_allowed_type)(&fully_qualified_name(&mut checker, symbol)),
                )
            }
        };
        if !is_allowed {
            ctx.diagnostic(OxcDiagnostic::warn(prop.message).with_label(node.span));
        }
    }
}

/// `getFullyQualifiedName(checker, symbol).toLowerCase()`, for example `react.attributes.key`.
fn fully_qualified_name(checker: &mut Checker, symbol: P<Symbol>) -> String {
    let mut current = symbol.declarations().first().and_then(|declaration| declaration.parent());
    if current.is_none() {
        return checker.get_fully_qualified_name_exported(symbol).cow_to_lowercase().into_owned();
    }
    let mut names = vec![symbol.name()];
    let mut is_global = false;
    let mut namespace = None;
    while let Some(node) = current {
        let name = node.name();
        match node.kind() {
            Kind::SourceFile => {
                namespace = node
                    .as_source_file()
                    .statements
                    .nodes()
                    .iter()
                    .find(|statement| statement.kind() == Kind::NamespaceExportDeclaration)
                    .and_then(|statement| statement.name());
                break;
            }
            // `declare global` has no name of its own
            Kind::ModuleDeclaration if ast::is_global_scope_augmentation(node) => {
                is_global = true;
            }
            Kind::InterfaceDeclaration
            | Kind::TypeAliasDeclaration
            | Kind::EnumDeclaration
            | Kind::ModuleDeclaration
            | Kind::FunctionDeclaration
            | Kind::ClassExpression
            | Kind::ClassDeclaration => names.extend(name.map(|name| name.text())),
            Kind::PropertySignature
            | Kind::PropertyDeclaration
            | Kind::MethodDeclaration
            | Kind::MethodSignature
            | Kind::PropertyAssignment
            | Kind::VariableDeclaration => {
                let name = name.filter(|name| name.kind() == Kind::Identifier);
                names.extend(name.map(|name| name.text()));
            }
            Kind::EnumMember => {
                let name = name.filter(|name| name.kind() != Kind::ComputedPropertyName);
                names.extend(name.map(|name| name.text()));
            }
            _ => {}
        }
        current = node.parent();
    }
    names.reverse();
    let name = names.join(".");
    // `export as namespace React` names the whole file
    let name = match namespace.filter(|_| !is_global).map(|namespace| namespace.text()) {
        Some(namespace) if name != namespace && !name.starts_with(&format!("{namespace}.")) => {
            format!("{namespace}.{name}")
        }
        _ => name,
    };
    name.cow_to_lowercase().into_owned()
}

/// Whether React shows nothing for a value of the type on the left of `&&`.
///
/// `getTypeVariants` of the original names the kinds of the type, and
/// `no-leaked-conditional-rendering` has a list of those that are safe.
///
/// @param `is_empty_text_safe` - Whether React shows nothing for `''`.
pub fn is_safe_condition(ty: P<Type>, is_empty_text_safe: bool) -> bool {
    let parts = union_constituents(&ty);
    let has = |flags: TypeFlags| parts.iter().any(|part| is_type_flag_set(*part, flags));
    if has(TypeFlags::Unknown | TypeFlags::Never) {
        return false;
    }
    // One part without a known value makes the whole group unsafe
    let are_truthy = |flags: TypeFlags| {
        parts.iter().filter(|part| is_type_flag_set(**part, flags)).all(|part| is_truthy(*part))
    };
    are_truthy(TypeFlags::NumberLike)
        && are_truthy(TypeFlags::BigIntLike)
        && (is_empty_text_safe || are_truthy(TypeFlags::StringLike))
}

/// Whether the type is a literal that counts as true.
fn is_truthy(ty: P<Type>) -> bool {
    if is_type_flag_set(ty, TypeFlags::StringLiteral) {
        return literal_text(ty).is_some_and(|text| !text.is_empty());
    }
    if is_type_flag_set(ty, TypeFlags::NumberLiteral) {
        return literal_text(ty).is_some_and(|text| text != "0");
    }
    is_type_flag_set(ty, TypeFlags::BigIntLiteral)
        && matches!(
            ty.as_literal_type().value(),
            Some(LiteralValue::BigInt(value)) if !value.base10_value.is_empty()
        )
}
