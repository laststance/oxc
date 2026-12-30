//! What the `nextjs` rules share: the reads of a JSX element that the originals of
//! `@next/eslint-plugin-next` make on its ESTree shape.

use std::borrow::Cow;

use oxc_ast::ast::{
    JSXAttribute, JSXAttributeItem, JSXAttributeName, JSXAttributeValue, JSXElementName,
    JSXOpeningElement,
};

use super::jsx_a11y::decode_jsx;

/// `node.name.name`, which is a string for `<a>` and not for `<a.b>` or `<a:b>`.
///
/// Every rule that looks for an element calls it.
pub fn element_name<'a>(name: &JSXElementName<'a>) -> Option<&'a str> {
    match name {
        JSXElementName::Identifier(identifier) => Some(identifier.name.as_str()),
        JSXElementName::IdentifierReference(identifier) => Some(identifier.name.as_str()),
        JSXElementName::ThisExpression(_) => Some("this"),
        JSXElementName::NamespacedName(_) | JSXElementName::MemberExpression(_) => None,
    }
}

/// `attribute.name.name`, which is a string for `a` and not for `a:b`.
pub fn attribute_name<'a>(attribute: &JSXAttribute<'a>) -> Option<&'a str> {
    match &attribute.name {
        JSXAttributeName::Identifier(identifier) => Some(identifier.name.as_str()),
        JSXAttributeName::NamespacedName(_) => None,
    }
}

/// The attributes without the spreads, as most originals filter them.
pub fn attributes<'a, 'b>(
    element: &'b JSXOpeningElement<'a>,
) -> impl Iterator<Item = &'b JSXAttribute<'a>> {
    element.attributes.iter().filter_map(|item| match item {
        JSXAttributeItem::Attribute(attribute) => Some(&**attribute),
        JSXAttributeItem::SpreadAttribute(_) => None,
    })
}

/// `attribute.value.value` of a value written as a string, with its entities replaced. `None` for
/// `{'a'}`, which holds no `value` of its own.
pub fn string_value<'a>(attribute: &JSXAttribute<'a>) -> Option<Cow<'a, str>> {
    let Some(JSXAttributeValue::StringLiteral(literal)) = &attribute.value else { return None };
    let raw = literal.value.as_str()?;
    Some(if raw.contains('&') { Cow::Owned(decode_jsx(raw)) } else { Cow::Borrowed(raw) })
}
