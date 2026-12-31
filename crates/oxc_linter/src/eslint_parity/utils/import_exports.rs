//! Assignments to `module.exports` and `exports`.

use oxc_ast::ast::{Expression, MemberExpression};
use oxc_semantic::NodeId;

use crate::context::LintContext;

/// Name after the dot, or between the brackets of `a[b]`, which ESTree also calls an identifier.
fn property_identifier<'c>(member: &'c MemberExpression<'_>) -> Option<&'c str> {
    match member {
        MemberExpression::StaticMemberExpression(member) => Some(member.property.name.as_str()),
        MemberExpression::ComputedMemberExpression(member) => {
            match member.expression.without_parentheses() {
                Expression::Identifier(name) => Some(name.name.as_str()),
                _ => None,
            }
        }
        MemberExpression::PrivateFieldExpression(_) => None,
    }
}

/// Whether the scope around a node has no variable of this name. Scopes further out do not count.
pub fn is_free(name: &str, node: NodeId, ctx: &LintContext<'_>) -> bool {
    let manager = ctx.scope_manager();
    let scope = &manager.scopes[manager.scope_of(node, ctx)];
    !scope.variables.iter().any(|variable| manager.variables[*variable].name == name)
}

/// Whether this is `module.exports`.
pub fn is_module_exports(member: &MemberExpression<'_>, ctx: &LintContext<'_>) -> bool {
    let Expression::Identifier(object) = member.object().without_parentheses() else {
        return false;
    };
    object.name == "module"
        && property_identifier(member) == Some("exports")
        && is_free("module", object.node_id(), ctx)
}

/// The names after `exports` or `module.exports`: `["a", "b"]` for `exports.a.b`.
///
/// @returns `None` for a member of another object.
pub fn named_cjs_export<'c>(
    member: &'c MemberExpression<'_>,
    ctx: &LintContext<'_>,
) -> Option<Vec<&'c str>> {
    let mut names = vec![];
    let mut current = member;
    let root = loop {
        names.push(property_identifier(current)?);
        let object = current.object().without_parentheses();
        match object.as_member_expression() {
            Some(inner) => current = inner,
            None => break object,
        }
    };
    names.reverse();
    if let Expression::Identifier(root) = root
        && root.name == "exports"
        && is_free("exports", root.node_id(), ctx)
    {
        return Some(names);
    }
    if is_module_exports(current, ctx) {
        names.remove(0);
        return Some(names);
    }
    None
}
