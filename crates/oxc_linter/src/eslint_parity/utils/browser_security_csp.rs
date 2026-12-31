//! Directives and sources of a Content Security Policy, `utils/csp-directive.js` of the plugin.

use cow_utils::CowUtils;

use oxc_ast::{AstKind, ast::*};
use oxc_semantic::NodeId;

use super::{
    browser_security::es_parent,
    js_text::{js_text, js_trim},
};
use crate::{
    context::LintContext,
    eslint_parity::{source_code::is_whitespace, utils::variables::references},
};

const CSP_FETCH_DIRECTIVES: [&str; 18] = [
    "child-src",
    "connect-src",
    "default-src",
    "fenced-frame-src",
    "font-src",
    "frame-src",
    "img-src",
    "manifest-src",
    "media-src",
    "object-src",
    "prefetch-src",
    "script-src",
    "script-src-elem",
    "script-src-attr",
    "style-src",
    "style-src-elem",
    "style-src-attr",
    "worker-src",
];

const CSP_OTHER_DIRECTIVES: [&str; 12] = [
    "base-uri",
    "sandbox",
    "form-action",
    "frame-ancestors",
    "navigate-to",
    "report-uri",
    "report-to",
    "require-trusted-types-for",
    "trusted-types",
    "upgrade-insecure-requests",
    "block-all-mixed-content",
    "require-sri-for",
];

/// Whether `name` is `kebab` or its camelCase spelling.
fn is_kebab_or_camel(name: &str, kebab: &str) -> bool {
    if name == kebab {
        return true;
    }
    // Both spellings start with the same letter, and this runs for most strings of a file
    if name.as_bytes().first() != kebab.as_bytes().first() {
        return false;
    }
    let mut parts = kebab.split('-');
    let Some(mut rest) = parts.next().and_then(|first| name.strip_prefix(first)) else {
        return false;
    };
    for part in parts {
        let mut letters = part.chars();
        let Some(first) = letters.next() else { return false };
        let Some(after) = rest
            .strip_prefix(first.to_ascii_uppercase())
            .and_then(|after| after.strip_prefix(letters.as_str()))
        else {
            return false;
        };
        rest = after;
    }
    rest.is_empty()
}

/// Whether a lowercase name is a directive that limits what the page may load.
pub fn is_fetch_directive_name(name: &str) -> bool {
    CSP_FETCH_DIRECTIVES
        .iter()
        .any(|kebab| name == *kebab || name == kebab.cow_replace('-', "").as_ref())
}

pub fn is_csp_directive_name(name: &str) -> bool {
    let mut all = CSP_FETCH_DIRECTIVES.iter().chain(&CSP_OTHER_DIRECTIVES);
    // The original also matches the lowercase name, which needs no copy for ASCII
    if name.is_ascii() {
        return all.any(|kebab| name.eq_ignore_ascii_case(kebab) || is_kebab_or_camel(name, kebab));
    }
    let lower = name.cow_to_lowercase();
    all.any(|kebab| is_kebab_or_camel(&lower, kebab) || is_kebab_or_camel(name, kebab))
}

/// Splits on `\s+` as JavaScript does.
pub fn split_whitespace(text: &str) -> impl Iterator<Item = &str> {
    text.split(is_whitespace).filter(|token| !token.is_empty())
}

/// The CSP keyword that a source stands for, quoted or not.
pub fn csp_source_keyword(source: &str) -> Option<&'static str> {
    let trimmed = js_trim(source).cow_to_lowercase();
    let unquoted =
        trimmed.strip_prefix('\'').and_then(|rest| rest.strip_suffix('\'')).unwrap_or(&trimmed);
    [
        "self",
        "none",
        "unsafe-eval",
        "wasm-unsafe-eval",
        "unsafe-inline",
        "unsafe-hashes",
        "strict-dynamic",
        "report-sample",
        "inline-speculation-rules",
        "unsafe-allow-redirects",
    ]
    .into_iter()
    .find(|keyword| *keyword == unquoted)
}

/// Whether a directive in the policy text lists this keyword.
pub fn policy_grants_keyword(policy: &str, keyword: &str) -> bool {
    policy.split(';').any(|segment| {
        let mut tokens = split_whitespace(segment);
        tokens.next().is_some_and(is_csp_directive_name)
            && tokens.any(|source| csp_source_keyword(source) == Some(keyword))
    })
}

/// Whether a string literal is an item of a CSP source list written as an array.
pub fn is_csp_source_list_element(literal: NodeId, ctx: &LintContext<'_>) -> bool {
    let array = es_parent(literal, ctx);
    if !matches!(array.kind(), AstKind::ArrayExpression(_)) {
        return false;
    }
    match es_parent(array.id(), ctx).kind() {
        // A computed key is none of these variants
        AstKind::ObjectProperty(property) => match &property.key {
            PropertyKey::StaticIdentifier(key) => is_csp_directive_name(&key.name),
            PropertyKey::StaticStringLiteral(key) => is_csp_directive_name(&js_text(key.value)),
            _ => false,
        },
        AstKind::VariableDeclarator(declarator) => {
            let scopes = ctx.scope_manager();
            matches!(declarator.id, BindingPattern::BindingIdentifier(_))
                && scopes
                    .declared_variables(declarator.node_id())
                    .iter()
                    .flat_map(|variable| references(&scopes.variables[*variable], ctx))
                    .any(|reference| {
                        reference.identifier.span.start >= declarator.span.end
                            && follows_directive_name(reference.identifier.node, ctx)
                    })
        }
        _ => false,
    }
}

/// Whether a template puts the value right after a directive name.
fn follows_directive_name(node_id: NodeId, ctx: &LintContext<'_>) -> bool {
    let mut current = node_id;
    // The original looks six nodes up
    for _ in 0..6 {
        if matches!(ctx.nodes().kind(current), AstKind::Program(_)) {
            return false;
        }
        let parent = es_parent(current, ctx);
        if let AstKind::TemplateLiteral(template) = parent.kind() {
            let slot = template
                .expressions
                .iter()
                .position(|expression| expression.without_parentheses().node_id() == current);
            let Some(before) = slot.and_then(|slot| template.quasis.get(slot)) else {
                return false;
            };
            return before
                .value
                .raw
                .split(|char| is_whitespace(char) || char == ';')
                .rfind(|token| !token.is_empty())
                .is_some_and(is_csp_directive_name);
        }
        current = parent.id();
    }
    false
}

/// The directives of a policy text, each with its lowercase name and its sources.
pub fn parse_policy(text: &str) -> Vec<(String, Vec<&str>)> {
    text.split(';')
        .filter_map(|segment| {
            let mut tokens = split_whitespace(segment);
            let name = tokens.next().filter(|name| is_csp_directive_name(name))?;
            Some((name.cow_to_lowercase().into_owned(), tokens.collect()))
        })
        .collect()
}
