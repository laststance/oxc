//! Shared parts of `@eslint-react/eslint-plugin`, ported from its packages `ast`, `core`, `jsx`,
//! `shared` and `var`.
//!
//! The original walks an ESTree. The helpers here take an Oxc [`AstKind`] and answer as if it were
//! the ESTree node of the same code, so a rule can follow the original line by line.

use oxc_ast::{AstKind, ast::ChainElement};
use oxc_span::{GetSpan, Span};

use crate::context::LintContext;

// #region ESTree view (package `ast`)

/// Removes type assertions, `!`, `<T>` arguments and optional chains around an expression.
///
/// Same as `Extract.unwrap`. It also removes parentheses, which ESTree does not have.
pub fn unwrap(mut node: AstKind<'_>) -> AstKind<'_> {
    loop {
        node = match node {
            AstKind::ParenthesizedExpression(it) => AstKind::from_expression(&it.expression),
            AstKind::TSAsExpression(it) => AstKind::from_expression(&it.expression),
            AstKind::TSSatisfiesExpression(it) => AstKind::from_expression(&it.expression),
            AstKind::TSTypeAssertion(it) => AstKind::from_expression(&it.expression),
            AstKind::TSNonNullExpression(it) => AstKind::from_expression(&it.expression),
            AstKind::TSInstantiationExpression(it) => AstKind::from_expression(&it.expression),
            AstKind::ChainExpression(it) => chain_element_kind(&it.expression),
            _ => return node,
        };
    }
}

fn chain_element_kind<'a>(element: &'a ChainElement<'a>) -> AstKind<'a> {
    match element {
        ChainElement::CallExpression(it) => AstKind::CallExpression(it),
        ChainElement::TSNonNullExpression(it) => AstKind::TSNonNullExpression(it),
        ChainElement::ComputedMemberExpression(it) => AstKind::ComputedMemberExpression(it),
        ChainElement::StaticMemberExpression(it) => AstKind::StaticMemberExpression(it),
        ChainElement::PrivateFieldExpression(it) => AstKind::PrivateFieldExpression(it),
    }
}

// #endregion

// #region React APIs (package `core`)

/// Whether a node reads the React API `api`, such as `createRef` or `Children.count`.
///
/// Same as `isAPI`. Only names count: `React.createRef`, `x.createRef` and `createRef` all match,
/// no matter where they come from. Text also counts, so `(new a.createRef)()` matches.
pub fn is_api(node: AstKind<'_>, api: &str, ctx: &LintContext<'_>) -> bool {
    let (rest, last) = match api.rsplit_once('.') {
        Some((rest, last)) => (Some(rest), last),
        None => (None, api),
    };
    match unwrap(node) {
        AstKind::IdentifierReference(it) => it.name == api,
        AstKind::StaticMemberExpression(it) => {
            it.property.name == last
                && rest.is_none_or(|rest| is_api(AstKind::from_expression(&it.object), rest, ctx))
        }
        // `#name` never equals an API name
        AstKind::PrivateFieldExpression(_) => false,
        node => {
            let text = ctx.source_range(node.span());
            text.strip_suffix(api).is_some_and(|before| before.is_empty() || before.ends_with('.'))
        }
    }
}

/// Span of `count` in `Children.count`, if a node reads the API `api` as a member.
///
/// The `no-children-*` rules call it for every member expression. ESTree also uses a member
/// expression for `implements React.Children.count`, where Oxc has a qualified name.
pub fn member_api_property(node: AstKind<'_>, api: &str, ctx: &LintContext<'_>) -> Option<Span> {
    match node {
        AstKind::StaticMemberExpression(it) if is_api(node, api, ctx) => Some(it.property.span),
        AstKind::TSQualifiedName(it)
            if is_api(node, api, ctx)
                && ctx
                    .nodes()
                    .ancestor_kinds(it.node_id())
                    .find(|kind| !matches!(kind, AstKind::TSQualifiedName(_)))
                    .is_some_and(|kind| matches!(kind, AstKind::TSClassImplements(_))) =>
        {
            Some(it.right.span)
        }
        _ => None,
    }
}

// #endregion
