//! Names of class and type members, as the rules of typescript-eslint compare and print them.

use std::borrow::Cow;

use oxc_ast::ast::{Expression, PropertyKey};
use oxc_span::GetSpan;
use oxc_syntax::{
    identifier::{is_identifier_part, is_identifier_start},
    number::ToJsString,
};

use super::{
    js_text::js_text,
    static_value::{static_value, to_string},
};
use crate::context::LintContext;

/// How the key of a class or type member is written, as typescript-eslint's `MemberNameType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemberNameType {
    Private,
    /// A literal key. Its name takes quotes if it is no identifier.
    Literal,
    Normal,
    Expression,
}

/// Name of a member key, without quotes or `#`. Any other computed key stands as written.
///
/// Rules that compare member names call it. ESTree does not tell `[a]` from `a`, so both are `a`.
pub fn member_name<'a>(
    key: &PropertyKey<'a>,
    ctx: &LintContext<'a>,
) -> (Cow<'a, str>, MemberNameType) {
    use MemberNameType::{Expression as Computed, Literal, Normal, Private};
    match key {
        PropertyKey::StaticIdentifier(name) => (Cow::Borrowed(name.name.as_str()), Normal),
        PropertyKey::PrivateIdentifier(name) => (Cow::Borrowed(name.name.as_str()), Private),
        PropertyKey::StaticStringLiteral(literal) => (js_text(literal.value), Literal),
        PropertyKey::StaticNumericLiteral(literal) => {
            (Cow::Owned(literal.value.to_js_string()), Literal)
        }
        PropertyKey::StaticBigIntLiteral(literal) => {
            (Cow::Borrowed(literal.value.as_str()), Literal)
        }
        _ => {
            let expression = key.to_expression().without_parentheses();
            if let Expression::Identifier(id) = expression {
                return (Cow::Borrowed(id.name.as_str()), Normal);
            }
            match literal_value(expression) {
                // ESTree calls a template no literal
                Some(value) if !matches!(expression, Expression::TemplateLiteral(_)) => {
                    (value, Literal)
                }
                _ => (Cow::Borrowed(ctx.source_range(expression.span())), Computed),
            }
        }
    }
}

/// String that typescript-eslint's `getStaticStringValue` reads from a literal or a plain template.
pub fn literal_value<'a>(expression: &Expression<'a>) -> Option<Cow<'a, str>> {
    Some(match expression {
        Expression::StringLiteral(literal) => js_text(literal.value),
        Expression::NumericLiteral(literal) => Cow::Owned(literal.value.to_js_string()),
        Expression::BigIntLiteral(literal) => Cow::Borrowed(literal.value.as_str()),
        Expression::BooleanLiteral(literal) => {
            Cow::Borrowed(if literal.value { "true" } else { "false" })
        }
        Expression::NullLiteral(_) => Cow::Borrowed("null"),
        Expression::RegExpLiteral(literal) => Cow::Borrowed(literal.raw?.as_str()),
        Expression::TemplateLiteral(template) => js_text(template.single_quasi()?),
        _ => return None,
    })
}

/// Name of a member the way typescript-eslint's `getStaticMemberAccessValue` reads a key.
///
/// Unlike [`member_name`], `[a]` is the value of the constant `a`, and `None` if that is unknown.
pub fn static_member_value<'a>(key: &'a PropertyKey<'a>, ctx: &LintContext<'a>) -> Option<String> {
    match key {
        PropertyKey::StaticIdentifier(name) => Some(name.name.to_string()),
        PropertyKey::PrivateIdentifier(name) => Some(name.name.to_string()),
        PropertyKey::StaticStringLiteral(literal) => Some(js_text(literal.value).into_owned()),
        PropertyKey::StaticNumericLiteral(literal) => Some(literal.value.to_js_string()),
        PropertyKey::StaticBigIntLiteral(literal) => Some(literal.value.to_string()),
        key => {
            let value = static_value(key.to_expression(), ctx)?;
            // A symbol has no text of its own here, so its path stands for it
            Some(to_string(&value).unwrap_or_else(|| format!("\0{value:?}")))
        }
    }
}

/// Whether typescript-eslint's `requiresQuoting` finds that a name is no identifier.
pub fn requires_quoting(name: &str) -> bool {
    // The original looks at UTF-16 units, so no character beyond them is part of a name
    let is_in_units = |char: char| char <= '\u{ffff}';
    let mut chars = name.chars();
    !chars.next().is_some_and(|first| is_identifier_start(first) && is_in_units(first))
        || !chars.all(|char| is_identifier_part(char) && is_in_units(char))
}

/// typescript-eslint's `getNameFromMember`: the name of a key as messages show it.
///
/// A private name keeps its `#`, and a literal that is no identifier gets quotes. Such a literal
/// stays apart from the other kinds, one that is an identifier counts as that identifier.
pub fn name_from_member<'a>(
    key: &PropertyKey<'a>,
    ctx: &LintContext<'a>,
) -> (Cow<'a, str>, MemberNameType) {
    let (name, name_type) = member_name(key, ctx);
    match name_type {
        MemberNameType::Private => (Cow::Owned(format!("#{name}")), name_type),
        MemberNameType::Literal if !requires_quoting(&name) => (name, MemberNameType::Normal),
        MemberNameType::Literal => (Cow::Owned(format!("\"{name}\"")), name_type),
        MemberNameType::Normal | MemberNameType::Expression => (name, name_type),
    }
}
