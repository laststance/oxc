//! Helpers that one half of the `browser_security` parity rules share.
//!
//! The originals walk an ESTree tree and ask `eslint-scope` about names. Oxc differs in places,
//! and these helpers close that gap: parentheses are nodes, a member access is three node types,
//! and a computed object key is told apart from a written one by its variant.

use std::borrow::Cow;

use oxc_ast::ast::*;
use oxc_str::JSStr;
use oxc_syntax::number::ToJsString;

/// The text of a JavaScript string. A lone surrogate, which UTF-8 cannot hold, is replaced.
///
/// Every helper here that reads a string literal or a template goes through it.
pub fn js_text(value: JSStr<'_>) -> Cow<'_, str> {
    value.as_str().map_or_else(|| Cow::Owned(value.display().to_string()), Cow::Borrowed)
}

/// `staticString` of `@interlace/eslint-devkit`: a string literal, or a template without `${}`.
///
/// Rules call it wherever the original only trusts text that is written out.
pub fn static_string<'a>(expression: &'a Expression<'a>) -> Option<Cow<'a, str>> {
    match expression.without_parentheses() {
        Expression::StringLiteral(literal) => Some(js_text(literal.value)),
        Expression::TemplateLiteral(template) => static_template(template),
        _ => None,
    }
}

/// The text of a template that has no `${}`.
pub fn static_template<'a>(template: &'a TemplateLiteral<'a>) -> Option<Cow<'a, str>> {
    if !template.expressions.is_empty() {
        return None;
    }
    let value = &template.quasis.first()?.value;
    Some(value.cooked.map_or(Cow::Borrowed(value.raw.as_str()), js_text))
}

/// `objectKeyName` of `@interlace/eslint-devkit`: the name of a key, when it is written out.
///
/// Rules call it for object literals. `[name]` has no written name, `["a"]` and `1` do.
pub fn key_name<'a>(key: &'a PropertyKey<'a>) -> Option<Cow<'a, str>> {
    match key {
        PropertyKey::StaticIdentifier(identifier) => Some(Cow::Borrowed(identifier.name.as_str())),
        PropertyKey::StaticStringLiteral(literal) => Some(js_text(literal.value)),
        PropertyKey::StaticNumericLiteral(literal) => Some(number_text(literal.value)),
        PropertyKey::StaticBigIntLiteral(_) | PropertyKey::PrivateIdentifier(_) => None,
        _ => {
            let expression = key.to_expression().without_parentheses();
            match expression {
                Expression::NumericLiteral(literal) => Some(number_text(literal.value)),
                _ => static_string(expression),
            }
        }
    }
}

/// `String(number)` in JavaScript.
fn number_text<'a>(value: f64) -> Cow<'a, str> {
    if value == 0.0 { Cow::Borrowed("0") } else { Cow::Owned(value.to_js_string()) }
}
