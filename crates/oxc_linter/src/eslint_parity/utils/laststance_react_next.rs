//! Helpers that the `@laststance/react-next` ESLint parity rules share.
//!
//! Each one rebuilds a function from `lib/utils/` of the original plugin.

use std::borrow::Cow;

use rustc_hash::FxHashSet;

use oxc_allocator::Allocator;
use oxc_ast::{
    AstKind,
    ast::{
        Expression, JSXAttributeItem, JSXAttributeName, JSXAttributeValue, JSXOpeningElement,
        ObjectExpression, ObjectPropertyKind, PropertyKey, StringLiteral,
    },
};
use oxc_semantic::ScopeId;
use oxc_syntax::xml_entities::decode_entities;

use crate::{context::LintContext, eslint_parity::source_code::is_whitespace};

/// `isComponentNameLoose`: the name matches `/^_?[A-Z]/`.
pub fn is_component_name_loose(name: &str) -> bool {
    name.strip_prefix('_').unwrap_or(name).starts_with(|char: char| char.is_ascii_uppercase())
}

/// A `settings['react-x']` entry, if it is a string with more than whitespace.
///
/// Rules read `version` and `polymorphicPropName` through it.
pub fn react_setting<'c>(ctx: &'c LintContext<'_>, key: &str) -> Option<&'c str> {
    ctx.settings()
        .json
        .as_ref()?
        .get("react-x")?
        .get(key)?
        .as_str()
        .filter(|value| !value.chars().all(is_whitespace))
}

/// Whether `settings['react-x'].version` names React 19 or later. No version means 19.
///
/// `no-forward-ref` and `no-context-provider` only run then.
pub fn is_react_19_or_later(ctx: &LintContext<'_>) -> bool {
    let Some(version) = react_setting(ctx, "version") else { return true };
    // `Number.parseInt` of the text before the first dot
    let major = version.split('.').next().unwrap_or_default().trim_start_matches(is_whitespace);
    let digits = major.strip_prefix('+').unwrap_or(major);
    let end = digits.find(|char: char| !char.is_ascii_digit()).unwrap_or(digits.len());
    // A number too long for `u64` is still large enough, a minus sign leaves no digits here
    end > 0 && digits[..end].parse::<u64>().map_or(true, |major| major >= 19)
}

/// Text of a JSX attribute string. ESTree decodes `&#98;` and friends, Oxc keeps them.
pub fn jsx_string<'a>(literal: &StringLiteral<'a>) -> Cow<'a, str> {
    let raw = literal.value.as_str().unwrap_or_default();
    if !raw.contains('&') {
        return Cow::Borrowed(raw);
    }
    let allocator = Allocator::default();
    let mut decoded = None;
    decode_entities(raw, &mut decoded, raw.len(), &allocator);
    match decoded {
        Some(decoded) => Cow::Owned(decoded.into_js_str().display().to_string()),
        None => Cow::Borrowed(raw),
    }
}

/// The object literal that a variable starts with, the way `getVariableDefinitionNode` finds it.
///
/// Only the first declaration counts. A destructured name resolves to the whole initializer.
fn object_of_variable<'a>(
    name: &str,
    scope_id: ScopeId,
    ctx: &LintContext<'a>,
) -> Option<&'a ObjectExpression<'a>> {
    let scoping = ctx.scoping();
    for scope_id in scoping.scope_ancestors(scope_id) {
        let Some(symbol_id) = scoping.get_binding(scope_id, name.into()) else {
            // Every function that is not an arrow has its own `arguments`
            let flags = scoping.scope_flags(scope_id);
            if name == "arguments" && flags.is_function() && !flags.is_arrow() {
                return None;
            }
            continue;
        };
        let declaration = scoping
            .symbol_redeclarations(symbol_id)
            .iter()
            .min_by_key(|redeclaration| redeclaration.span.start)
            .map_or_else(|| scoping.symbol_declaration(symbol_id), |first| first.declaration);
        let AstKind::VariableDeclarator(declarator) = ctx.nodes().kind(declaration) else {
            return None;
        };
        return match declarator.init.as_ref()?.without_parentheses() {
            Expression::ObjectExpression(object) => Some(object),
            _ => None,
        };
    }
    None
}

/// Whether a key that is not computed spells `name`, bare or in quotes.
fn is_key_named(key: &PropertyKey<'_>, name: &str) -> bool {
    match key {
        PropertyKey::StaticIdentifier(key) => key.name == name,
        PropertyKey::StaticStringLiteral(key) => key.value == name,
        _ => false,
    }
}

/// Whether an object literal sets `name`, also through spreads of other object literals.
fn has_property<'a>(
    name: &str,
    object: &ObjectExpression<'a>,
    scope_id: ScopeId,
    seen: &mut FxHashSet<&'a str>,
    ctx: &LintContext<'a>,
) -> bool {
    object.properties.iter().any(|property| match property {
        ObjectPropertyKind::ObjectProperty(property) => is_key_named(&property.key, name),
        ObjectPropertyKind::MethodProperty(property) => is_key_named(&property.key, name),
        ObjectPropertyKind::SpreadProperty(spread) => match spread.argument.without_parentheses() {
            Expression::Identifier(argument) => {
                seen.insert(argument.name.as_str())
                    && object_of_variable(&argument.name, scope_id, ctx)
                        .is_some_and(|object| has_property(name, object, scope_id, seen, ctx))
            }
            Expression::ObjectExpression(object) => has_property(name, object, scope_id, seen, ctx),
            _ => false,
        },
    })
}

/// `getJsxAttribute`: the last attribute that sets `name`, directly or through a spread.
///
/// Spreads count if they spread an object literal or a variable that starts with one.
///
/// @param `scope_id` - Scope of the element, where spread variables are looked up.
pub fn find_jsx_attribute<'a, 'b>(
    element: &'b JSXOpeningElement<'a>,
    name: &str,
    scope_id: ScopeId,
    ctx: &LintContext<'a>,
) -> Option<&'b JSXAttributeItem<'a>> {
    element.attributes.iter().rev().find(|attribute| match attribute {
        JSXAttributeItem::Attribute(attribute) => {
            matches!(&attribute.name, JSXAttributeName::Identifier(identifier) if identifier.name == name)
        }
        JSXAttributeItem::SpreadAttribute(spread) => {
            let object = match spread.argument.without_parentheses() {
                Expression::ObjectExpression(object) => Some(&**object),
                Expression::Identifier(argument) => {
                    object_of_variable(&argument.name, scope_id, ctx)
                }
                _ => None,
            };
            object.is_some_and(|object| {
                has_property(name, object, scope_id, &mut FxHashSet::default(), ctx)
            })
        }
    })
}

/// `getStaticJsxAttributeStringValue`: the string that an attribute is written with.
pub fn static_attribute_string<'a>(attribute: &JSXAttributeItem<'a>) -> Option<Cow<'a, str>> {
    let JSXAttributeItem::Attribute(attribute) = attribute else { return None };
    match attribute.value.as_ref()? {
        JSXAttributeValue::StringLiteral(literal) => Some(jsx_string(literal)),
        JSXAttributeValue::ExpressionContainer(container) => {
            match container.expression.as_expression()?.without_parentheses() {
                Expression::StringLiteral(literal) => literal.value.as_str().map(Cow::Borrowed),
                _ => None,
            }
        }
        _ => None,
    }
}
