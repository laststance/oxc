//! Whether `no-unused-vars` counts a variable as used. Both versions of the rule call it.

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes::{self},
        scope_manager::{DefinitionKind, Reference, ScopeIndex, ScopeManager, Variable},
    },
};
use oxc_ast::{AstKind, ast::Expression};
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

/// Whether any reference uses the variable for something else than giving it its next value, as
/// `no-unused-vars` decides it.
///
/// Both versions of the rule call it. The TypeScript rule also skips uses from types.
///
/// @param `skips` - References that the caller does not count.
pub fn is_used_variable<'a>(
    variable: &Variable<'a>,
    manager: &ScopeManager<'a>,
    ctx: &LintContext<'a>,
    skips: impl Fn(&Reference<'a>) -> bool,
) -> bool {
    // Functions that can call themselves by this name
    let functions: Vec<NodeId> = variable
        .defs
        .iter()
        .filter_map(|def| match def.kind {
            DefinitionKind::FunctionName => Some(def.node),
            DefinitionKind::Variable => match ctx.nodes().kind(def.node) {
                AstKind::VariableDeclarator(declarator) => {
                    match declarator.init.as_ref()?.without_parentheses() {
                        Expression::FunctionExpression(function) => Some(function.node_id.get()),
                        Expression::ArrowFunctionExpression(arrow) => Some(arrow.node_id.get()),
                        _ => None,
                    }
                }
                _ => None,
            },
            _ => None,
        })
        .collect();
    let mut right_side: Option<Span> = None;
    variable.references.iter().any(|reference| {
        let reference = &manager.references[*reference];
        let for_itself = is_read_for_itself(reference, right_side, ctx);
        right_side = next_right_side(reference, right_side, manager, ctx);
        reference.is_read
            && !for_itself
            && !skips(reference)
            && !is_inside_blocks(reference.from, &functions, manager)
    })
}

/// Whether the reference comes from the inside of one of these nodes.
pub fn is_inside_blocks(scope: ScopeIndex, blocks: &[NodeId], manager: &ScopeManager) -> bool {
    !blocks.is_empty()
        && std::iter::successors(Some(scope), |scope| manager.scopes[*scope].upper)
            .any(|scope| blocks.contains(&manager.scopes[scope].block))
}

/// Whether nothing takes the value of the expression.
fn is_unused_value(node: NodeId, ctx: &LintContext) -> bool {
    let span = ctx.nodes().get_node(node).span();
    let parent = estree_nodes::parent(node, ctx);
    match parent.kind() {
        AstKind::ExpressionStatement(_) => true,
        AstKind::SequenceExpression(sequence) => {
            let is_last = sequence
                .expressions
                .last()
                .is_some_and(|last| last.without_parentheses().span() == span);
            !is_last || is_unused_value(parent.id(), ctx)
        }
        _ => false,
    }
}

/// The assignment or update that writes the identifier of a reference.
///
/// The reference of `a` in `a = 1`, `a += 1` and `a++` sits right below the expression.
fn writer(node: NodeId, ctx: &LintContext) -> (NodeId, Option<Span>) {
    let parent = estree_nodes::parent(node, ctx);
    let target = ctx.nodes().get_node(node).span();
    let right = match parent.kind() {
        AstKind::AssignmentExpression(assignment) if assignment.left.span() == target => {
            Some(assignment.right.span())
        }
        _ => None,
    };
    (parent.id(), right)
}

fn is_in_loop(node: NodeId, ctx: &LintContext) -> bool {
    for kind in ctx.nodes().ancestor_kinds(node) {
        match kind {
            AstKind::Function(_) | AstKind::ArrowFunctionExpression(_) => return false,
            AstKind::ForStatement(_)
            | AstKind::ForInStatement(_)
            | AstKind::ForOfStatement(_)
            | AstKind::WhileStatement(_)
            | AstKind::DoWhileStatement(_) => return true,
            _ => {}
        }
    }
    false
}

/// The right side of `a = ...`, if its value can only be read by `a` itself.
fn next_right_side(
    reference: &Reference,
    previous: Option<Span>,
    manager: &ScopeManager,
    ctx: &LintContext,
) -> Option<Span> {
    let node = reference.identifier.node;
    if let Some(previous) = previous
        && previous.contains_inclusive(reference.identifier.span)
    {
        return Some(previous);
    }
    let (assignment, right) = writer(node, ctx);
    let variable = &manager.variables[reference.resolved?];
    let can_be_used_later = manager.scopes[reference.from].variable_scope
        != manager.scopes[variable.scope].variable_scope
        || is_in_loop(node, ctx);
    right.filter(|_| !can_be_used_later && is_unused_value(assignment, ctx))
}

/// Whether the read only feeds the next value of the same variable, as in `a = a + 1`.
fn is_read_for_itself(reference: &Reference, right_side: Option<Span>, ctx: &LintContext) -> bool {
    if !reference.is_read {
        return false;
    }
    let node = reference.identifier.node;
    let span = reference.identifier.span;
    let parent = estree_nodes::parent(node, ctx);
    let is_own_update = match parent.kind() {
        AstKind::AssignmentExpression(assignment) => {
            !assignment.operator.is_logical()
                && assignment.left.span() == span
                && is_unused_value(parent.id(), ctx)
        }
        AstKind::UpdateExpression(_) => is_unused_value(parent.id(), ctx),
        _ => false,
    };
    is_own_update
        || right_side.is_some_and(|right| {
            right.contains_inclusive(span) && !is_in_stored_function(node, right, ctx)
        })
}

/// Whether the read sits in a function that the right side keeps or passes on.
fn is_in_stored_function(node: NodeId, right: Span, ctx: &LintContext) -> bool {
    let function = ctx.nodes().ancestors(node).find(|ancestor| {
        matches!(ancestor.kind(), AstKind::Function(_) | AstKind::ArrowFunctionExpression(_))
    });
    let Some(function) = function else { return false };
    if !right.contains_inclusive(function.span()) {
        return false;
    }
    let mut current = function.id();
    loop {
        let span = ctx.nodes().get_node(current).span();
        let parent = estree_nodes::parent(current, ctx);
        if !right.contains_inclusive(parent.span()) {
            return false;
        }
        match parent.kind() {
            AstKind::SequenceExpression(sequence) => {
                if sequence
                    .expressions
                    .last()
                    .is_some_and(|last| last.without_parentheses().span() != span)
                {
                    return false;
                }
            }
            AstKind::CallExpression(call) => {
                return call.callee.without_parentheses().span() != span;
            }
            AstKind::NewExpression(new) => return new.callee.without_parentheses().span() != span,
            AstKind::AssignmentExpression(_)
            | AstKind::TaggedTemplateExpression(_)
            | AstKind::YieldExpression(_)
            // ESTree types whose name ends in `Statement` or `Declaration`
            | AstKind::FunctionBody(_)
            | AstKind::BlockStatement(_)
            | AstKind::ExpressionStatement(_)
            | AstKind::ReturnStatement(_)
            | AstKind::VariableDeclaration(_)
            | AstKind::IfStatement(_)
            | AstKind::ForStatement(_)
            | AstKind::ForInStatement(_)
            | AstKind::ForOfStatement(_)
            | AstKind::WhileStatement(_)
            | AstKind::DoWhileStatement(_)
            | AstKind::SwitchStatement(_)
            | AstKind::ThrowStatement(_)
            | AstKind::TryStatement(_)
            | AstKind::LabeledStatement(_)
            | AstKind::WithStatement(_) => return true,
            AstKind::Function(function) if function.is_declaration() => return true,
            AstKind::Class(class) if class.is_declaration() => return true,
            _ => {}
        }
        current = parent.id();
    }
}

/// Whether ESTree has a `RestElement` as the last property of the pattern around this property.
///
/// `no-unused-vars` calls it for `ignoreRestSiblings`, in both versions.
pub fn has_rest_sibling(node: NodeId, ctx: &LintContext) -> bool {
    let span = ctx.nodes().get_node(node).span();
    let parent = ctx.nodes().parent_node(node);
    let pattern = match parent.kind() {
        AstKind::BindingProperty(property) if property.value.span() == span => {
            ctx.nodes().parent_node(parent.id())
        }
        AstKind::AssignmentTargetPropertyIdentifier(property) if property.init.is_none() => {
            ctx.nodes().parent_node(parent.id())
        }
        AstKind::AssignmentTargetPropertyProperty(property) if property.binding.span() == span => {
            ctx.nodes().parent_node(parent.id())
        }
        _ => return false,
    };
    match pattern.kind() {
        AstKind::ObjectPattern(pattern) => pattern.rest.is_some(),
        AstKind::ObjectAssignmentTarget(target) => target.rest.is_some(),
        _ => false,
    }
}
