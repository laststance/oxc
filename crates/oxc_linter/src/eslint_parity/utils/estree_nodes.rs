//! Looks at the tree the way ESTree shapes it.
//!
//! Oxc keeps nodes that ESTree does not have. Parentheses are the common one: a rule that asks for
//! the parent of `b` in `a = (b)` expects the assignment.

use oxc_ast::{
    AstKind,
    ast::{Argument, Expression, FunctionType, MemberExpression, Statement},
};
use oxc_semantic::{AstNode, NodeId};
use oxc_span::GetSpan;

use crate::context::LintContext;

/// Closest node around `node` that is not a pair of parentheses.
pub fn parent<'c, 'a>(node: NodeId, ctx: &'c LintContext<'a>) -> &'c AstNode<'a> {
    let mut parent = ctx.nodes().parent_node(node);
    while matches!(parent.kind(), AstKind::ParenthesizedExpression(_)) {
        parent = ctx.nodes().parent_node(parent.id());
    }
    parent
}

/// Name of an identifier, which ESLint reads as `node.name`. Other expressions have none.
pub fn identifier_name<'a>(expression: &Expression<'a>) -> Option<&'a str> {
    match expression.without_parentheses() {
        Expression::Identifier(id) => Some(id.name.as_str()),
        _ => None,
    }
}

/// Name of the property that a member expression reads, which ESLint reads as `node.property.name`.
///
/// Like there, `a[b]` gives `b`, because rules that skip the check for `computed` see that name.
pub fn property_name<'a>(member: &MemberExpression<'a>) -> Option<&'a str> {
    match member {
        MemberExpression::ComputedMemberExpression(member) => identifier_name(&member.expression),
        MemberExpression::StaticMemberExpression(member) => Some(member.property.name.as_str()),
        MemberExpression::PrivateFieldExpression(member) => Some(member.field.name.as_str()),
    }
}

/// Matches the `:function` selector. Declarations without a body are other nodes in ESTree.
pub fn is_function(kind: AstKind) -> bool {
    match kind {
        AstKind::ArrowFunctionExpression(_) => true,
        AstKind::Function(function) => matches!(
            function.r#type,
            FunctionType::FunctionDeclaration | FunctionType::FunctionExpression
        ),
        _ => false,
    }
}

/// Whether a field of a node holds the given child. Parentheses around it do not matter.
pub fn is_expression(expression: &Expression, node: NodeId) -> bool {
    expression.without_parentheses().node_id() == node
}

/// Like [`is_expression`], for one argument of a call.
pub fn is_argument(argument: &Argument, node: NodeId) -> bool {
    match argument {
        Argument::SpreadElement(spread) => spread.node_id() == node,
        argument => is_expression(argument.to_expression(), node),
    }
}

/// `b` in every node that ESTree shapes as the `AssignmentPattern` `a = b`.
pub fn default_value(node: AstKind<'_>) -> Option<&Expression<'_>> {
    match node {
        AstKind::AssignmentPattern(pattern) => Some(&pattern.right),
        AstKind::AssignmentTargetWithDefault(target) => Some(&target.init),
        AstKind::AssignmentTargetPropertyIdentifier(property) => property.init.as_ref(),
        AstKind::FormalParameter(parameter) => parameter.initializer.as_deref(),
        _ => None,
    }
}

/// Whether ESLint treats the file as an ES module.
///
/// Its config makes every `.ts`, `.tsx` and `.cts` file a module by default. Oxc calls one without
/// `import` and `export` a script, and `.cts` CommonJS.
pub fn is_module(ctx: &LintContext) -> bool {
    let is_ts_file =
        || ctx.file_extension().is_some_and(|ext| ext == "ts" || ext == "tsx" || ext == "cts");
    ctx.source_type().is_module() || is_ts_file()
}

/// Whether an assignment or a destructuring pattern writes to a member expression.
pub fn is_assigned_member(member: NodeId, ctx: &LintContext) -> bool {
    match parent(member, ctx).kind() {
        AstKind::AssignmentExpression(assignment) => {
            assignment.left.span() == ctx.nodes().get_node(member).span()
        }
        AstKind::ArrayAssignmentTarget(_) | AstKind::AssignmentTargetRest(_) => true,
        // The member can also be the key or the default value
        AstKind::AssignmentTargetPropertyProperty(property) => {
            property.binding.span() == ctx.nodes().get_node(member).span()
        }
        AstKind::AssignmentTargetWithDefault(target) => {
            target.binding.span() == ctx.nodes().get_node(member).span()
        }
        _ => false,
    }
}

/// Whether the TypeScript parser reads the statement as a directive of a `static` block.
///
/// ESLint's own parser and Oxc only know directives of files and functions. Rules that treat
/// directives in their own way call it next to a check for `AstKind::Directive`.
pub fn is_static_block_directive(statement: NodeId, ctx: &LintContext) -> bool {
    ctx.source_type().is_typescript()
        && matches!(
            ctx.nodes().parent_kind(statement),
            AstKind::StaticBlock(block) if block
                .body
                .iter()
                .take_while(|statement| matches!(
                    statement,
                    Statement::ExpressionStatement(it)
                        if matches!(it.expression, Expression::StringLiteral(_))
                ))
                .any(|other| other.node_id() == statement)
        )
}
