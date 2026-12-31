//! Members of `window` and its other names, as `no-eval` and `no-implied-eval` follow them.

use oxc_ast::AstKind;
use oxc_semantic::AstNode;
use oxc_span::{GetSpan, Span};

use super::{
    ast_utils::static_string_value,
    estree_nodes::{is_heritage_member, parent},
    scope_manager::Variable,
    variables::references,
};
use crate::context::LintContext;

/// Name and span of the property that an ESTree `MemberExpression` reads, also through a chain.
///
/// `no-implicit-coercion` calls it for the callee of `indexOf`.
pub fn member_property<'a>(node: &AstNode<'a>, ctx: &LintContext<'a>) -> Option<(String, Span)> {
    match node.kind() {
        AstKind::ChainExpression(chain) => {
            let member = chain.expression.as_member_expression()?;
            member_property(ctx.nodes().get_node(member.node_id()), ctx)
        }
        AstKind::StaticMemberExpression(member) => {
            Some((member.property.name.to_string(), member.property.span))
        }
        AstKind::ComputedMemberExpression(member) => {
            let key = member.expression.without_parentheses();
            Some((static_string_value(key)?, key.span()))
        }
        // `implements window.a` is a member expression to typescript-estree
        AstKind::TSQualifiedName(name) if is_heritage_member(node, ctx) => {
            Some((name.right.name.to_string(), name.right.span))
        }
        _ => None,
    }
}

/// The members that code reads from the global object, also as `window.window.eval`.
///
/// @param `object` - The variable of `window`, `global` and so on.
///
/// @returns Each member node with the name and the span of its property.
pub fn global_members<'c, 'a>(
    object: &'c Variable<'a>,
    ctx: &'c LintContext<'a>,
) -> impl Iterator<Item = (&'c AstNode<'a>, String, Span)> {
    references(object, ctx).filter_map(|reference| {
        let mut node = parent(reference.identifier.node, ctx);
        loop {
            let (property, span) = member_property(node, ctx)?;
            if property != object.name {
                return Some((node, property, span));
            }
            node = parent(node.id(), ctx);
        }
    })
}
