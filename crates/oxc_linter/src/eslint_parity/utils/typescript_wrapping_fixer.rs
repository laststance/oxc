//! `getWrappingFixer` of `@typescript-eslint/eslint-plugin`, which puts code around a node and adds
//! parentheses and semicolons where the result would mean something else without them.

use oxc_ast::AstKind;
use oxc_semantic::NodeId;
use oxc_span::GetSpan;

use crate::context::LintContext;

use super::typescript::{estree_parent_node, is_parenthesized, is_same_expression};

/// Code that replaces `node`.
///
/// Rules call it for their fixes and suggestions, and pass the result to `fixer.replace`.
///
/// @param `inner` - The part of `node` to keep. It is `node` itself if nothing goes away.
/// @param `wrap` - Gets the code of `inner` and returns it with more code around it.
pub fn wrap_node<'a>(
    node: AstKind<'a>,
    inner: AstKind<'a>,
    ctx: &LintContext<'a>,
    wrap: impl FnOnce(&str) -> String,
) -> String {
    let mut code = wrap(&inner_code(node, inner, ctx));
    if is_weak_precedence_parent(node, ctx) && !is_parenthesized(node.node_id(), ctx) {
        code = format!("({code})");
    }
    if code.starts_with(['`', '(', '[']) && is_missing_semicolon_before(node, ctx) {
        code.insert(0, ';');
    }
    code
}

/// Code of `inner` for the place of `node`.
pub fn inner_code<'a>(node: AstKind<'a>, inner: AstKind<'a>, ctx: &LintContext<'a>) -> String {
    let code = ctx.source_range(inner.span());
    // `() => {}` would hold a block instead of an object
    let is_returned_object = matches!(inner, AstKind::ObjectExpression(_))
        && matches!(estree_parent_node(node.node_id(), ctx).kind(),
            AstKind::ArrowFunctionExpression(it)
                if it.body.as_expression().is_some_and(|body| is_same_expression(body, node.node_id())));
    if !is_strong_precedence_node(inner) || is_returned_object {
        format!("({code})")
    } else {
        code.to_string()
    }
}

/// Whether a node means the same under every parent.
pub fn is_strong_precedence_node(node: AstKind<'_>) -> bool {
    // `is_literal` also takes a template, which gets parentheses here
    node.is_literal() && !matches!(node, AstKind::TemplateLiteral(_))
        || matches!(
            node,
            AstKind::IdentifierReference(_)
                | AstKind::IdentifierName(_)
                | AstKind::BindingIdentifier(_)
                | AstKind::TSTypeReference(_)
                | AstKind::ArrayExpression(_)
                | AstKind::ObjectExpression(_)
                | AstKind::StaticMemberExpression(_)
                | AstKind::ComputedMemberExpression(_)
                | AstKind::PrivateFieldExpression(_)
                | AstKind::CallExpression(_)
                | AstKind::NewExpression(_)
                | AstKind::TaggedTemplateExpression(_)
                | AstKind::TSInstantiationExpression(_)
        )
}

/// Whether another expression in this place could bind to its parent in another way.
pub fn is_weak_precedence_parent<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
    let id = node.node_id();
    match estree_parent_node(id, ctx).kind() {
        AstKind::UpdateExpression(_)
        | AstKind::UnaryExpression(_)
        | AstKind::BinaryExpression(_)
        | AstKind::PrivateInExpression(_)
        | AstKind::LogicalExpression(_)
        | AstKind::ConditionalExpression(_)
        | AstKind::AwaitExpression(_) => true,
        AstKind::StaticMemberExpression(it) => is_same_expression(&it.object, id),
        AstKind::ComputedMemberExpression(it) => is_same_expression(&it.object, id),
        AstKind::PrivateFieldExpression(it) => is_same_expression(&it.object, id),
        AstKind::CallExpression(it) => is_same_expression(&it.callee, id),
        AstKind::NewExpression(it) => is_same_expression(&it.callee, id),
        AstKind::TaggedTemplateExpression(it) => is_same_expression(&it.tag, id),
        _ => false,
    }
}

/// Whether the node starts a statement and the statement before it has no semicolon.
fn is_missing_semicolon_before<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
    let source = ctx.source_code();
    let mut node = node.node_id();
    loop {
        let parent = estree_parent_node(node, ctx);
        if let AstKind::ExpressionStatement(statement) = parent.kind()
            && let Some(before) = source.token_before(statement.span.start)
        {
            // The first statement of a block follows the brace
            let has_statement_before = match ctx.nodes().parent_kind(parent.id()) {
                AstKind::Program(_) => true,
                AstKind::BlockStatement(it) => before.start() != it.span.start,
                AstKind::FunctionBody(it) => before.start() != it.span.start,
                _ => false,
            };
            if has_statement_before && source.value(before) != ";" {
                return true;
            }
        }
        if !is_left_hand_side(node, parent.kind()) {
            return false;
        }
        node = parent.id();
    }
}

/// Whether the parent starts with the node.
fn is_left_hand_side(node: NodeId, parent: AstKind<'_>) -> bool {
    match parent {
        AstKind::UpdateExpression(_) => true,
        AstKind::BinaryExpression(it) => is_same_expression(&it.left, node),
        AstKind::LogicalExpression(it) => is_same_expression(&it.left, node),
        AstKind::AssignmentExpression(it) => !is_same_expression(&it.right, node),
        AstKind::ConditionalExpression(it) => is_same_expression(&it.test, node),
        AstKind::CallExpression(it) => is_same_expression(&it.callee, node),
        AstKind::TaggedTemplateExpression(it) => is_same_expression(&it.tag, node),
        _ => false,
    }
}
