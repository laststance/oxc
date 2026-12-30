use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::{AstNode, NodeId};
use oxc_span::GetSpan;
use oxc_syntax::operator::UnaryOperator;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        eslint_a::{skip_chain_to_member, static_member_name},
        eslint_blocks::member_expression,
        estree_nodes::{is_argument, parent},
        scope_manager::{ScopeIndex, ScopeKind, ScopeManager},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoImportAssign;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows changing an imported name, and the members of a namespace import.
    ///
    /// ### Why is this bad?
    ///
    /// Imports are read-only, so such a change throws a `TypeError`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import mod from "mod";
    /// mod = 0;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import mod from "mod";
    /// mod.prop = 0;
    /// ```
    NoImportAssign,
    eslint,
    correctness,
    version = "1.100.0",
    short_description = "Disallow assigning to imported bindings.",
);

/// Whether the member expression is written to by an assignment or a destructuring pattern.
fn is_assignment_left(member: &AstNode, ctx: &LintContext) -> bool {
    let id = member.id();
    let span = member.span();
    match parent(id, ctx).kind() {
        AstKind::AssignmentExpression(assignment) => assignment.left.span() == span,
        AstKind::ArrayAssignmentTarget(_) | AstKind::AssignmentTargetRest(_) => true,
        // The member can also be a computed key or a default value of an object pattern
        AstKind::AssignmentTargetPropertyProperty(property) => property.binding.span() == span,
        AstKind::AssignmentTargetWithDefault(target) => target.binding.span() == span,
        _ => false,
    }
}

/// Whether the member expression is the operand of `++`, `--` or `delete`.
fn is_operand_of_mutation(member: &AstNode, ctx: &LintContext) -> bool {
    let mut node = member;
    let mut around = parent(node.id(), ctx);
    if matches!(around.kind(), AstKind::ChainExpression(_)) {
        node = around;
        around = parent(node.id(), ctx);
    }
    match around.kind() {
        AstKind::UpdateExpression(update) => update.argument.span() == node.span(),
        AstKind::UnaryExpression(unary) => unary.operator == UnaryOperator::Delete,
        _ => false,
    }
}

/// Whether the member expression is the variable of a `for-in` or `for-of` loop.
fn is_iteration_variable(member: &AstNode, ctx: &LintContext) -> bool {
    match parent(member.id(), ctx).kind() {
        AstKind::ForInStatement(statement) => statement.left.span() == member.span(),
        AstKind::ForOfStatement(statement) => statement.left.span() == member.span(),
        _ => false,
    }
}

/// Whether the name is the first argument of a function such as `Object.assign`.
fn is_argument_of_mutation_function<'a>(
    id: NodeId,
    scope: ScopeIndex,
    scopes: &ScopeManager<'a>,
    ctx: &LintContext<'a>,
) -> bool {
    let AstKind::CallExpression(call) = parent(id, ctx).kind() else { return false };
    if !call.arguments.first().is_some_and(|argument| is_argument(argument, id)) {
        return false;
    }
    let Some(member) = skip_chain_to_member(&call.callee) else { return false };
    let Expression::Identifier(object) = member.object().without_parentheses() else {
        return false;
    };
    let Some(method) = static_member_name(member) else { return false };
    let is_mutation = match object.name.as_str() {
        "Object" => matches!(
            method.as_str(),
            "assign" | "defineProperty" | "defineProperties" | "freeze" | "setPrototypeOf"
        ),
        "Reflect" => matches!(
            method.as_str(),
            "defineProperty" | "deleteProperty" | "set" | "setPrototypeOf"
        ),
        _ => false,
    };
    if !is_mutation {
        return false;
    }
    // The name of the object is looked up from the scope of the `import`, which can hold its own
    let inner = scopes.scope_of(object.node_id(), ctx);
    let is_inside = std::iter::successors(Some(inner), |inner| scopes.scopes[*inner].upper)
        .any(|outer| outer == scope);
    scopes.variable_by_name(if is_inside { inner } else { scope }, &object.name).is_some_and(
        |variable| scopes.scopes[scopes.variables[variable].scope].kind == ScopeKind::Global,
    )
}

/// The assignment, update, call or loop that the name is changed by, else the name itself.
fn write_node<'a, 'c>(id: NodeId, ctx: &'c LintContext<'a>) -> &'c AstNode<'a> {
    ctx.nodes()
        .ancestors(id)
        .find(|node| {
            matches!(
                node.kind(),
                AstKind::AssignmentExpression(_)
                    | AstKind::UpdateExpression(_)
                    | AstKind::UnaryExpression(_)
                    | AstKind::CallExpression(_)
                    | AstKind::ForInStatement(_)
                    | AstKind::ForOfStatement(_)
            )
        })
        .unwrap_or_else(|| ctx.nodes().get_node(id))
}

impl Rule for NoImportAssign {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::ImportDeclaration(_) = node.kind() else { return };
        let scopes = ctx.scope_manager();
        let scope = scopes.scope_of(node.id(), ctx);
        for &variable in scopes.declared_variables(node.id()) {
            let variable = &scopes.variables[variable];
            let checks_members = variable.defs.iter().any(|definition| {
                matches!(ctx.nodes().kind(definition.node), AstKind::ImportNamespaceSpecifier(_))
            });
            let mut previous = None;
            for &reference in &variable.references {
                let reference = &scopes.references[reference];
                let id = reference.identifier.node;
                // A default value in a pattern writes twice
                if previous == Some(id) {
                    continue;
                }
                previous = Some(id);
                let name = variable.name;
                let message = if reference.is_write {
                    format!("'{name}' is read-only.")
                } else if checks_members && is_member_write(id, scope, scopes, ctx) {
                    format!("The members of '{name}' are read-only.")
                } else {
                    continue;
                };
                ctx.diagnostic(OxcDiagnostic::warn(message).with_label(write_node(id, ctx).span()));
            }
        }
    }
}

/// Whether the code around the name changes a member of it.
fn is_member_write<'a>(
    id: NodeId,
    scope: ScopeIndex,
    scopes: &ScopeManager<'a>,
    ctx: &LintContext<'a>,
) -> bool {
    let around = parent(id, ctx);
    let is_object = member_expression(around, ctx)
        .is_some_and(|member| member.object == ctx.nodes().get_node(id).span());
    (is_object
        && (is_assignment_left(around, ctx)
            || is_operand_of_mutation(around, ctx)
            || is_iteration_variable(around, ctx)))
        || is_argument_of_mutation_function(id, scope, scopes, ctx)
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoImportAssign>();
}
