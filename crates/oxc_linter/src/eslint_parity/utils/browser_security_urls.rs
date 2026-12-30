//! Which machine a URL reaches, and what code does with it: `utils/loopback-hosts.js`,
//! `utils/protocol-inspection.js`, `utils/transport-ownership.js`, `utils/namespace-uris.js` and
//! `utils/regexp-anchoring.js` of the plugin.

use std::borrow::Cow;

use cow_utils::CowUtils;
use lazy_regex::{Lazy, Regex, lazy_regex};

use oxc_ast::{AstKind, ast::*};
use oxc_semantic::NodeId;
use oxc_syntax::operator::BinaryOperator;

use super::{
    browser_security::*,
    browser_security_csp::split_whitespace,
    browser_security_scope::*,
    js_text::{js_text, literal_value},
    scope_manager::ScopeIndex,
};
use crate::{context::LintContext, eslint_parity::utils::variables::scope_of};

/// Whether a pattern is anchored at both ends and leaves no `.` unescaped.
pub fn is_anchored_host_pattern(pattern: &str) -> bool {
    if !pattern.starts_with('^') || !pattern.ends_with('$') || pattern.ends_with("\\$") {
        return false;
    }
    let (mut escaped, mut in_class) = (false, false);
    for char in pattern.chars() {
        match char {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            ']' if in_class => in_class = false,
            _ if in_class => {}
            '[' => in_class = true,
            '.' => return false,
            _ => {}
        }
    }
    true
}

/// `pattern.test(…)` with an anchored pattern, written here or held in a variable.
pub fn is_anchored_regexp_test<'a>(call: &'a CallExpression<'a>, ctx: &LintContext<'a>) -> bool {
    let Some(callee) = Member::of(&call.callee) else { return false };
    let object = match callee.object {
        Expression::Identifier(name) => resolve_initializer(name, ctx),
        other => Some(other),
    };
    matches!(callee.key, MemberKey::Identifier("test"))
        && matches!(object, Some(Expression::RegExpLiteral(literal))
            if is_anchored_host_pattern(&literal.regex.pattern.text))
}

static URL_AUTHORITY: Lazy<Regex> = lazy_regex!(r"^([a-zA-Z][a-zA-Z0-9+.-]*:)//([^/?#]*)");

/// The lowercase host of a URL that is written with `//`, without user and port.
fn host_of(value: &str) -> Option<String> {
    let authority = URL_AUTHORITY.captures(value)?.get(2)?.as_str();
    let mut host = &authority[authority.rfind('@').map_or(0, |at| at + 1)..];
    if let Some((before, port)) = host.rsplit_once(':')
        && !port.is_empty()
        && port.bytes().all(|byte| byte.is_ascii_digit())
    {
        host = before;
    }
    Some(host.cow_to_lowercase().into_owned())
}

/// Whether the host stays on the machine, whatever the scheme is.
pub fn is_loopback_host(value: &str) -> bool {
    host_of(value).is_some_and(|host| {
        matches!(host.as_str(), "localhost" | "127.0.0.1" | "0.0.0.0" | "[::1]" | "::1")
    })
}

/// An `http:` or `ws:` URL to this machine.
pub fn is_loopback_url(value: &str) -> bool {
    let is_web = URL_AUTHORITY.captures(value).is_some_and(|captures| {
        let scheme = &captures[1];
        scheme.eq_ignore_ascii_case("http:") || scheme.eq_ignore_ascii_case("ws:")
    });
    is_web && is_loopback_host(value)
}

/// A URL of a domain that is reserved for examples and tests.
pub fn is_reserved_example_url(value: &str) -> bool {
    host_of(value).is_some_and(|host| {
        matches!(host.as_str(), "example.com" | "example.org" | "example.net" | "example.edu")
            || [".example", ".invalid", ".localhost", ".test"].iter().any(|top| host.ends_with(top))
    })
}

/// A URL that sends nothing to another machine.
pub fn is_non_transmitting_url(value: &str) -> bool {
    is_loopback_url(value) || is_reserved_example_url(value)
}

/// Whether the text is what code looks for, not what it connects to.
///
/// @param `relational` - Whether `<` and its like count as comparisons too.
pub fn is_protocol_inspection(node_id: NodeId, relational: bool, ctx: &LintContext<'_>) -> bool {
    match es_parent(node_id, ctx).kind() {
        AstKind::CallExpression(call) => {
            let Some(method) = Member::of(&call.callee).and_then(|callee| callee.property_name())
            else {
                return false;
            };
            match method.as_ref() {
                // Only the first argument of `replace` is looked for, the second is written
                "replace" | "replaceAll" => argument_is(&call.arguments, 0, node_id),
                "startsWith" | "endsWith" | "includes" | "indexOf" | "lastIndexOf" | "search"
                | "match" | "matchAll" | "test" | "split" => true,
                _ => false,
            }
        }
        AstKind::BinaryExpression(binary) => {
            binary.operator.is_equality() || (relational && binary.operator.is_compare())
        }
        _ => false,
    }
}

/// The string that the node is a part of, through templates and `+`.
fn argument_ancestor(node_id: NodeId, ctx: &LintContext<'_>) -> NodeId {
    let mut current = node_id;
    loop {
        let parent = es_parent(current, ctx);
        let joins = match parent.kind() {
            AstKind::TemplateLiteral(_) => true,
            AstKind::BinaryExpression(binary) => binary.operator == BinaryOperator::Addition,
            _ => false,
        };
        if !joins {
            return current;
        }
        current = parent.id();
    }
}

/// The property name, where a template as a key does not count.
fn quoted_property_name<'a>(member: &Member<'a>) -> Option<Cow<'a, str>> {
    match member.key {
        MemberKey::Identifier(name) => Some(Cow::Borrowed(name)),
        MemberKey::Computed(Expression::StringLiteral(key)) => Some(js_text(key.value)),
        _ => None,
    }
}

/// `fetch(…)`, or a request method of `axios`.
pub fn is_request_call<'a>(
    call: &'a CallExpression<'a>,
    scope: ScopeIndex,
    ctx: &LintContext<'a>,
) -> bool {
    let callee = call.callee.without_parentheses();
    if global_object(callee, &["fetch"]).is_some() {
        return true;
    }
    let Some(member) = Member::of(callee) else { return false };
    if !quoted_property_name(&member).is_some_and(|name| {
        matches!(name.as_ref(), "get" | "post" | "put" | "delete" | "patch" | "head" | "options")
    }) {
        return false;
    }
    module_binding_from(member.object, scope, ctx).is_some_and(|bound| bound.module == "axios")
        || identifier(member.object).is_some_and(|object| object.name == "axios")
}

/// Whether the node is the URL that a request call gets.
pub fn is_request_call_site_url(node_id: NodeId, ctx: &LintContext<'_>) -> bool {
    let argument = argument_ancestor(node_id, ctx);
    let AstKind::CallExpression(call) = es_parent(argument, ctx).kind() else { return false };
    argument_is(&call.arguments, 0, argument) && is_request_call(call, scope_of(node_id, ctx), ctx)
}

pub fn is_websocket_constructor<'a>(callee: &'a Expression<'a>) -> bool {
    global_object(callee, &["WebSocket"]).is_some()
}

/// Whether the node is the URL that `new WebSocket` gets.
pub fn is_websocket_constructor_url(node_id: NodeId, ctx: &LintContext<'_>) -> bool {
    let argument = argument_ancestor(node_id, ctx);
    matches!(es_parent(argument, ctx).kind(), AstKind::NewExpression(new)
        if is_websocket_constructor(&new.callee) && argument_is(&new.arguments, 0, argument))
}

/// Whether the browser loads something from the node's text into the page.
pub fn is_subresource_position(node_id: NodeId, ctx: &LintContext<'_>) -> bool {
    let value = argument_ancestor(node_id, ctx);
    let parent = es_parent(value, ctx);
    match parent.kind() {
        AstKind::JSXAttribute(_) => is_subresource_attribute(parent.id(), ctx),
        AstKind::JSXExpressionContainer(_) => {
            let attribute = es_parent(parent.id(), ctx);
            matches!(attribute.kind(), AstKind::JSXAttribute(_))
                && is_subresource_attribute(attribute.id(), ctx)
        }
        AstKind::AssignmentExpression(assignment) => {
            assignment.right.without_parentheses().node_id() == value
                && Member::of_target(&assignment.left)
                    .and_then(|target| quoted_property_name(&target))
                    .is_some_and(|name| matches!(name.as_ref(), "src" | "srcset" | "poster"))
        }
        AstKind::CallExpression(call) => {
            let is_argument = || {
                (0..call.arguments.len()).any(|index| argument_is(&call.arguments, index, value))
            };
            if identifier(&call.callee).is_some_and(|callee| callee.name == "importScripts") {
                return is_argument();
            }
            let method = Member::of(&call.callee).and_then(|callee| quoted_property_name(&callee));
            match method.as_deref() {
                Some("importScripts") => is_argument(),
                Some("setAttribute") => {
                    argument_is(&call.arguments, 1, value)
                        && matches!(
                            call.arguments.first().and_then(Argument::as_expression)
                                .map(Expression::without_parentheses),
                            Some(Expression::StringLiteral(name)) if matches!(
                                js_text(name.value).cow_to_lowercase().as_ref(),
                                "src" | "srcset" | "poster"
                            )
                        )
                }
                _ => false,
            }
        }
        _ => false,
    }
}

/// An attribute such as `<img src>` that makes the browser fetch.
fn is_subresource_attribute(attribute: NodeId, ctx: &LintContext<'_>) -> bool {
    let AstKind::JSXAttribute(found) = ctx.nodes().kind(attribute) else { return false };
    let JSXAttributeName::Identifier(attribute_name) = &found.name else { return false };
    let AstKind::JSXOpeningElement(element) = es_parent(attribute, ctx).kind() else {
        return false;
    };
    let JSXElementName::Identifier(tag) = &element.name else { return false };
    let attributes: &[&str] = match tag.name.as_str() {
        "img" | "source" => &["src", "srcSet", "srcset"],
        "image" => &["src", "href", "xlinkHref"],
        "script" | "iframe" | "frame" | "embed" | "audio" | "track" | "input" => &["src"],
        "link" => &["href"],
        "object" => &["data"],
        "video" => &["src", "poster"],
        "form" => &["action"],
        _ => return false,
    };
    attributes.contains(&attribute_name.name.as_str())
        && (tag.name != "link" || has_fetching_rel(element, ctx))
}

/// Whether the first `rel` of a `<link>` is one that loads the `href`.
fn has_fetching_rel<'a>(element: &'a JSXOpeningElement<'a>, ctx: &LintContext<'a>) -> bool {
    let rel = element.attributes.iter().find_map(|item| {
        let JSXAttributeItem::Attribute(attribute) = item else { return None };
        let JSXAttributeName::Identifier(name) = &attribute.name else { return None };
        (name.name == "rel").then_some(&attribute.value)
    });
    let Some(Some(JSXAttributeValue::StringLiteral(value))) = rel else { return false };
    let value = literal_value(value, ctx);
    split_whitespace(&value.cow_to_lowercase()).any(|token| {
        matches!(
            token,
            "stylesheet"
                | "preload"
                | "modulepreload"
                | "prefetch"
                | "prerender"
                | "icon"
                | "apple-touch-icon"
                | "apple-touch-startup-image"
                | "mask-icon"
                | "manifest"
                | "preconnect"
                | "dns-prefetch"
        )
    })
}

/// `new URL(value).hostname`, or `None` where that throws.
pub fn url_hostname(value: &str) -> Option<String> {
    url::Url::parse(value).ok().map(|url| url.host_str().unwrap_or_default().to_string())
}

/// A URL that browsers treat as safe to reach over `http:`.
pub fn is_trustworthy_local_url(value: &str) -> bool {
    url_hostname(value).is_some_and(|host| {
        matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1" | "[::1]" | "0.0.0.0")
            || host.ends_with(".localhost")
    })
}

static BARE_SCHEME: Lazy<Regex> = lazy_regex!(r"^[a-zA-Z][a-zA-Z0-9+.-]*:$");

static AUTHORITY_PREFIX: Lazy<Regex> =
    lazy_regex!(r"^[a-zA-Z][a-zA-Z0-9+.-]*://(?:|[a-zA-Z0-9-]+\.|[^/@?#]*@)$");

/// Whether the node is one entry of a list of URL prefixes, which code matches against.
pub fn is_in_scheme_prefix_table(node_id: NodeId, ctx: &LintContext<'_>) -> bool {
    let AstKind::ArrayExpression(array) = es_parent(node_id, ctx).kind() else { return false };
    array.elements.len() >= 2
        && array.elements.iter().all(|element| {
            let Some(Expression::StringLiteral(literal)) =
                element.as_expression().map(Expression::without_parentheses)
            else {
                return false;
            };
            let value = js_text(literal.value);
            value.is_empty() || BARE_SCHEME.is_match(&value) || AUTHORITY_PREFIX.is_match(&value)
        })
}

/// `/^ws:\/\//i`
pub fn is_cleartext_websocket(value: &str) -> bool {
    value.get(..5).is_some_and(|scheme| scheme.eq_ignore_ascii_case("ws://"))
}
