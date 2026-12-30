//! What a storage key and a stored value say: `sensitive-value-evidence` of the plugin.
//!
//! The rules about web storage, IndexedDB and Cache Storage share it.

use std::borrow::Cow;

use rustc_hash::FxHashMap;
use serde::de::IgnoredAny;

use oxc_ast::{AstKind, ast::*};
use oxc_semantic::{NodeId, Semantic};
use oxc_syntax::operator::BinaryOperator;

use super::browser_security_b::{
    Member, estree_ancestors, find_variable, global_object, identifier_name, join_quasis,
    module_binding, resolve_initializer, resolve_string_key,
};

/// Stands for a part of a key that the code does not spell out.
const UNKNOWN: &str = "*";

/// `resolveStorageArea`: which of `names` the object is, however it was reached.
///
/// Follows `const { localStorage: store } = window`, but no other variable.
pub fn storage_area<'a>(
    expression: &'a Expression<'a>,
    semantic: &Semantic<'a>,
    names: &[&str],
) -> Option<Cow<'a, str>> {
    let Expression::Identifier(identifier) = expression.without_parentheses() else {
        return global_object(expression, names);
    };
    let Some(symbol_id) = find_variable(identifier, semantic) else {
        let name = identifier.name.as_str();
        return names.contains(&name).then_some(Cow::Borrowed(name));
    };
    let declaration = semantic.nodes().kind(semantic.scoping().symbol_declaration(symbol_id));
    let AstKind::VariableDeclarator(declarator) = declaration else { return None };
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
    semantic: &Semantic<'a>,
    follow_binding: bool,
) -> Option<Cow<'a, str>> {
    let expression = expression.without_parentheses();
    match expression {
        Expression::TemplateLiteral(template) => {
            return Some(Cow::Owned(join_quasis(template, UNKNOWN)));
        }
        Expression::BinaryExpression(binary) if binary.operator == BinaryOperator::Addition => {
            let left = key_text(&binary.left, semantic, follow_binding);
            let right = key_text(&binary.right, semantic, follow_binding);
            if left.is_none() && right.is_none() {
                return None;
            }
            let part = |text: Option<Cow<'a, str>>| text.unwrap_or(Cow::Borrowed(UNKNOWN));
            return Some(Cow::Owned(part(left).into_owned() + &part(right)));
        }
        Expression::Identifier(identifier) if follow_binding => {
            if let Some(init) = resolve_initializer(identifier, semantic)
                && matches!(init, Expression::TemplateLiteral(_) | Expression::BinaryExpression(_))
                && let Some(composed) = key_text(init, semantic, false)
            {
                return Some(composed);
            }
        }
        _ => {}
    }
    resolve_string_key(expression, semantic)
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
            decoded.push(char::from((accumulator >> bits) as u8));
        }
    }
    serde_json::from_str::<FxHashMap<String, IgnoredAny>>(&decoded)
        .is_ok_and(|header| header.contains_key("alg"))
}

/// `hasProvableJwtValue`: the value is a token literal, or comes from a JWT library.
pub fn is_provable_jwt<'a>(
    expression: &'a Expression<'a>,
    semantic: &Semantic<'a>,
    follow_binding: bool,
) -> bool {
    match expression.without_parentheses() {
        Expression::StringLiteral(literal) => literal.value.as_str().is_some_and(is_jwt_text),
        Expression::TemplateLiteral(template) if template.expressions.is_empty() => {
            template.quasis.first().is_some_and(|quasi| is_jwt_text(&quasi.value.raw))
        }
        Expression::CallExpression(call) => module_binding(&call.callee, semantic)
            .is_some_and(|binding| matches!(binding.module.as_ref(), "jsonwebtoken" | "jose")),
        Expression::Identifier(identifier) if follow_binding => {
            resolve_initializer(identifier, semantic)
                .is_some_and(|init| is_provable_jwt(init, semantic, false))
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
fn is_open_then_parameter<'a>(
    identifier: &IdentifierReference<'a>,
    semantic: &Semantic<'a>,
) -> bool {
    let Some(symbol_id) = find_variable(identifier, semantic) else { return false };
    let declaration: NodeId = semantic.scoping().symbol_declaration(symbol_id);
    let is_parameter = match semantic.nodes().kind(declaration) {
        AstKind::FormalParameter(_) | AstKind::FormalParameterRest(_) => true,
        AstKind::BindingRestElement(_) => {
            matches!(semantic.nodes().parent_kind(declaration), AstKind::FormalParameters(_))
        }
        _ => false,
    };
    if !is_parameter {
        return false;
    }
    let function = semantic.nodes().ancestors(declaration).find(|node| {
        matches!(node.kind(), AstKind::Function(_) | AstKind::ArrowFunctionExpression(_))
    });
    let Some(function) = function else { return false };
    let Some(AstKind::CallExpression(call)) = estree_ancestors(function.id(), semantic).next()
    else {
        return false;
    };
    Member::of(&call.callee)
        .is_some_and(|callee| callee.is_named_one_of(&["then"]) && is_caches_open(callee.object))
}

/// `isCacheStorageReceiver`: the object is a cache that `caches.open` gave.
pub fn is_cache_receiver<'a>(expression: &'a Expression<'a>, semantic: &Semantic<'a>) -> bool {
    if is_caches_open(expression) {
        return true;
    }
    let Expression::Identifier(identifier) = expression.without_parentheses() else {
        return false;
    };
    resolve_initializer(identifier, semantic).is_some_and(is_caches_open)
        || is_open_then_parameter(identifier, semantic)
}

/// `isIndexedDbStoreReceiver`: an object store, or a variable up to three steps from one.
pub fn is_object_store<'a>(
    expression: &'a Expression<'a>,
    semantic: &Semantic<'a>,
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
        && resolve_initializer(identifier, semantic)
            .is_some_and(|init| is_object_store(init, semantic, hops - 1))
}

/// `isIdbWrapperDatabase`: a variable that holds what the `idb` package returned.
pub fn is_idb_database<'a>(expression: &'a Expression<'a>, semantic: &Semantic<'a>) -> bool {
    let Expression::Identifier(identifier) = expression.without_parentheses() else {
        return false;
    };
    let Some(init) = resolve_initializer(identifier, semantic) else { return false };
    let Expression::CallExpression(call) = unwrap_await(init) else { return false };
    module_binding(&call.callee, semantic).is_some_and(|binding| binding.module == "idb")
}
