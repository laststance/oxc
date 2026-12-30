//! What code reads and writes in the browser's stores: cookies, web storage, IndexedDB and Cache
//! Storage. `sensitive-value-evidence` of the plugin and the helpers of its cookie rules.

use std::{borrow::Cow, sync::LazyLock};

use cow_utils::CowUtils;
use lazy_regex::Regex;

use oxc_ast::{AstKind, ast::*};
use oxc_syntax::operator::BinaryOperator;

use super::{
    browser_security::{Member, estree_ancestors, global_object, join_quasis},
    browser_security_scope::{module_binding, resolve_initializer, resolve_string_key},
    estree_nodes::identifier_name,
    variables::{parameter_function, variable_of},
};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        browser_security::js_regex,
        js_text::{js_text, js_trim},
    },
};

/// Stands for a part of a key that the code does not spell out.
const UNKNOWN: &str = "*";

/// `resolveStorageArea`: which of `names` the object is, however it was reached.
///
/// Follows `const { localStorage: store } = window`, but no other variable.
pub fn storage_area<'a>(
    expression: &'a Expression<'a>,
    ctx: &LintContext<'a>,
    names: &[&str],
) -> Option<Cow<'a, str>> {
    let Expression::Identifier(identifier) = expression.without_parentheses() else {
        return global_object(expression, names);
    };
    let variable = variable_of(identifier, ctx).filter(|variable| !variable.defs.is_empty());
    let Some(variable) = variable else {
        let name = identifier.name.as_str();
        return names.contains(&name).then_some(Cow::Borrowed(name));
    };
    // Only the first declaration counts, also for a name with more than one
    let AstKind::VariableDeclarator(declarator) = ctx.nodes().kind(variable.defs.first()?.node)
    else {
        return None;
    };
    let BindingPattern::ObjectPattern(pattern) = &declarator.id else { return None };
    let init = identifier_name(declarator.init.as_ref()?)?;
    if !matches!(init, "window" | "self" | "globalThis") {
        return None;
    }
    pattern.properties.iter().find_map(|property| {
        // A computed `[localStorage]` counts too, as the original only looks at the node type
        let key = match &property.key {
            PropertyKey::StaticIdentifier(key) => key.name.as_str(),
            PropertyKey::Identifier(key) => key.name.as_str(),
            _ => return None,
        };
        let is_binding = matches!(&property.value, BindingPattern::BindingIdentifier(value)
            if value.name == identifier.name);
        (names.contains(&key) && is_binding).then_some(Cow::Borrowed(key))
    })
}

/// `resolveKeyText`: the text of a key, with `*` where a part is unknown.
pub fn key_text<'a>(
    expression: &'a Expression<'a>,
    ctx: &LintContext<'a>,
    follow_binding: bool,
) -> Option<Cow<'a, str>> {
    let expression = expression.without_parentheses();
    match expression {
        Expression::TemplateLiteral(template) => {
            return Some(Cow::Owned(join_quasis(template, UNKNOWN)));
        }
        Expression::BinaryExpression(binary) if binary.operator == BinaryOperator::Addition => {
            let left = key_text(&binary.left, ctx, follow_binding);
            let right = key_text(&binary.right, ctx, follow_binding);
            if left.is_none() && right.is_none() {
                return None;
            }
            let part = |text: Option<Cow<'a, str>>| text.unwrap_or(Cow::Borrowed(UNKNOWN));
            return Some(Cow::Owned(part(left).into_owned() + &part(right)));
        }
        Expression::Identifier(identifier) if follow_binding => {
            if let Some(init) = resolve_initializer(identifier, ctx)
                && matches!(init, Expression::TemplateLiteral(_) | Expression::BinaryExpression(_))
                && let Some(composed) = key_text(init, ctx, false)
            {
                return Some(composed);
            }
        }
        _ => {}
    }
    resolve_string_key(expression, ctx)
}

/// Whether the string is a JSON Web Token: three base64url parts and a header with `alg`.
fn is_jwt_text(value: &str) -> bool {
    let is_base64url =
        |part: &str| part.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte));
    let mut parts = value.split('.');
    let (Some(header), Some(payload), Some(signature), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    if header.len() < 8
        || payload.len() < 2
        || ![header, payload, signature].into_iter().all(is_base64url)
    {
        return false;
    }
    let (mut bits, mut accumulator, mut decoded) = (0, 0_u32, String::new());
    for byte in header.bytes() {
        let digit = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'-' => 62,
            _ => 63,
        };
        accumulator = (accumulator << 6) | u32::from(digit);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            // `String.fromCharCode` of one byte
            decoded.push(char::from((accumulator >> bits).to_le_bytes()[0]));
        }
    }
    // Only an object passes, as `"alg" in header` asks
    let header = serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&decoded);
    header.is_ok_and(|header| header.contains_key("alg"))
}

/// `hasProvableJwtValue`: the value is a token literal, or comes from a JWT library.
pub fn is_provable_jwt<'a>(
    expression: &'a Expression<'a>,
    ctx: &LintContext<'a>,
    follow_binding: bool,
) -> bool {
    match expression.without_parentheses() {
        Expression::StringLiteral(literal) => literal.value.as_str().is_some_and(is_jwt_text),
        Expression::TemplateLiteral(template) if template.expressions.is_empty() => {
            template.quasis.first().is_some_and(|quasi| is_jwt_text(&quasi.value.raw))
        }
        Expression::CallExpression(call) => module_binding(&call.callee, ctx)
            .is_some_and(|binding| matches!(binding.module.as_ref(), "jsonwebtoken" | "jose")),
        Expression::Identifier(identifier) if follow_binding => {
            resolve_initializer(identifier, ctx)
                .is_some_and(|init| is_provable_jwt(init, ctx, false))
        }
        _ => false,
    }
}

/// One `await` in front of a call makes no difference to the checks below.
fn unwrap_await<'a>(expression: &'a Expression<'a>) -> &'a Expression<'a> {
    match expression.without_parentheses() {
        Expression::AwaitExpression(awaited) => awaited.argument.without_parentheses(),
        other => other,
    }
}

/// The method of a call written `object.method(…)`, and its object.
fn method_call<'a>(expression: &'a Expression<'a>) -> Option<(Cow<'a, str>, &'a Expression<'a>)> {
    let Expression::CallExpression(call) = unwrap_await(expression) else { return None };
    let callee = Member::of(&call.callee)?;
    Some((callee.property_name()?, callee.object))
}

fn is_caches_open<'a>(expression: &'a Expression<'a>) -> bool {
    method_call(expression).is_some_and(|(method, object)| {
        method == "open" && global_object(object, &["caches"]).is_some()
    })
}

/// Whether the name is a parameter of the function passed to `caches.open(…).then`.
fn is_open_then_parameter<'a>(identifier: &IdentifierReference<'a>, ctx: &LintContext<'a>) -> bool {
    let Some(function) = variable_of(identifier, ctx).and_then(parameter_function) else {
        return false;
    };
    let Some(AstKind::CallExpression(call)) = estree_ancestors(function, ctx).next() else {
        return false;
    };
    Member::of(&call.callee)
        .is_some_and(|callee| callee.is_named_one_of(&["then"]) && is_caches_open(callee.object))
}

/// `isCacheStorageReceiver`: the object is a cache that `caches.open` gave.
pub fn is_cache_receiver<'a>(expression: &'a Expression<'a>, ctx: &LintContext<'a>) -> bool {
    if is_caches_open(expression) {
        return true;
    }
    let Expression::Identifier(identifier) = expression.without_parentheses() else {
        return false;
    };
    resolve_initializer(identifier, ctx).is_some_and(is_caches_open)
        || is_open_then_parameter(identifier, ctx)
}

/// `isIndexedDbStoreReceiver`: an object store, or a variable up to three steps from one.
pub fn is_object_store<'a>(
    expression: &'a Expression<'a>,
    ctx: &LintContext<'a>,
    hops: u8,
) -> bool {
    if method_call(expression)
        .is_some_and(|(method, _)| matches!(method.as_ref(), "objectStore" | "createObjectStore"))
    {
        return true;
    }
    let Expression::Identifier(identifier) = expression.without_parentheses() else {
        return false;
    };
    hops > 0
        && resolve_initializer(identifier, ctx)
            .is_some_and(|init| is_object_store(init, ctx, hops - 1))
}

/// `isIdbWrapperDatabase`: a variable that holds what the `idb` package returned.
pub fn is_idb_database<'a>(expression: &'a Expression<'a>, ctx: &LintContext<'a>) -> bool {
    let Expression::Identifier(identifier) = expression.without_parentheses() else {
        return false;
    };
    let Some(init) = resolve_initializer(identifier, ctx) else { return false };
    let Expression::CallExpression(call) = unwrap_await(init) else { return false };
    module_binding(&call.callee, ctx).is_some_and(|binding| binding.module == "idb")
}

/// Marks a part of a cookie string that the code does not spell out.
const OPAQUE: &str = "\0";

/// `staticCookieText` of the plugin: the written parts of a cookie string.
pub fn static_cookie_text<'a>(
    expression: &'a Expression<'a>,
    ctx: &LintContext<'a>,
    follow_binding: bool,
) -> Option<String> {
    match expression.without_parentheses() {
        Expression::StringLiteral(literal) => Some(js_text(literal.value).into_owned()),
        Expression::TemplateLiteral(template) => Some(join_quasis(template, OPAQUE)),
        Expression::BinaryExpression(binary) if binary.operator == BinaryOperator::Addition => {
            let left = static_cookie_text(&binary.left, ctx, follow_binding);
            let right = static_cookie_text(&binary.right, ctx, follow_binding);
            if left.is_none() && right.is_none() {
                return None;
            }
            let part = |text: Option<String>| text.unwrap_or_else(|| OPAQUE.to_string());
            Some(part(left) + &part(right))
        }
        Expression::Identifier(identifier) if follow_binding => {
            static_cookie_text(resolve_initializer(identifier, ctx)?, ctx, false)
        }
        _ => None,
    }
}

/// `cookieNameFrom` of the plugin: the name before the first `=`, if it is written out.
pub fn cookie_name_from(text: &str) -> Option<&str> {
    let equals = text.find('=')?;
    let name = js_trim(&text[..equals]);
    (equals > 0 && !name.contains(OPAQUE)).then_some(name)
}

static COOKIE_EXPIRY: LazyLock<Regex> =
    LazyLock::new(|| js_regex(r";\s*(?:max-age\s*=\s*(?:0|-[0-9]+)|expires\s*=)"));

/// `isCookieDeletion` of the plugin: an empty value with an expiry only removes a cookie.
pub fn is_cookie_deletion(text: &str) -> bool {
    let pair = text.split(';').next().unwrap_or_default();
    pair.find('=').is_some_and(|equals| {
        js_trim(&pair[equals + 1..]).is_empty()
            && COOKIE_EXPIRY.is_match(&text.cow_to_ascii_lowercase())
    })
}

/// Whether the assignment writes `document.cookie`.
pub fn is_document_cookie(member: &Member<'_>) -> bool {
    member.member_name(None).is_some_and(|name| name == "cookie")
        && global_object(member.object, &["document"]).is_some()
}
