use rustc_hash::{FxHashMap, FxHashSet};

use oxc_ast::{
    AstKind,
    ast::{
        AssignmentExpression, AssignmentTarget, BindingPattern, Expression, FormalParameters,
        MethodDefinitionKind, MethodDefinitionType, PropertyDefinitionType,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::AssignmentOperator;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        ast_utils::static_string_value, estree_nodes, scope_manager::DefinitionKind,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUnnecessaryParameterPropertyAssignment;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows assigning a parameter property to the field of the same name in the constructor.
    ///
    /// ### Why is this bad?
    ///
    /// A parameter property already does this assignment.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// class Foo {
    ///   constructor(public bar: string) {
    ///     this.bar = bar;
    ///   }
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// class Foo {
    ///   constructor(public bar: string) {}
    /// }
    /// ```
    NoUnnecessaryParameterPropertyAssignment,
    typescript,
    suspicious,
    version = "1.100.0",
    short_description = "Disallow unnecessary assignment of constructor property parameter.",
);

/// What one class body has assigned so far.
#[derive(Default)]
struct Class<'a> {
    before_constructor: FxHashSet<String>,
    before_unnecessary: FxHashSet<String>,
    unnecessary: Vec<(&'a str, Span)>,
}

impl Rule for NoUnnecessaryParameterPropertyAssignment {
    fn run_once(&self, ctx: &LintContext<'_>) {
        let mut classes: FxHashMap<NodeId, Class> = FxHashMap::default();
        // Nodes are in source order, so earlier assignments come first
        for node in ctx.nodes() {
            let AstKind::AssignmentExpression(assignment) = node.kind() else { continue };
            let Some(class) = ctx
                .nodes()
                .ancestors(node.id())
                .find(|ancestor| matches!(ancestor.kind(), AstKind::ClassBody(_)))
            else {
                continue;
            };
            let class = classes.entry(class.id()).or_default();
            check_constructor(assignment, node.id(), class, ctx);
            check_property_definition(assignment, node.id(), class, ctx);
        }
        for class in classes.into_values() {
            for (name, span) in class.unnecessary {
                if !class.before_constructor.contains(name) {
                    ctx.diagnostic(
                        OxcDiagnostic::warn(
                            "This assignment is unnecessary since it is already assigned by a parameter property.",
                        )
                        .with_label(span),
                    );
                }
            }
        }
    }
}

/// Name of the member that `this.name` or `this["name"]` writes.
fn this_property(target: &AssignmentTarget) -> Option<String> {
    let is_this =
        |object: &Expression| matches!(object.without_parentheses(), Expression::ThisExpression(_));
    match target {
        AssignmentTarget::StaticMemberExpression(member) if is_this(&member.object) => {
            Some(member.property.name.to_string())
        }
        AssignmentTarget::ComputedMemberExpression(member) if is_this(&member.object) => {
            static_string_value(&member.expression)
        }
        _ => None,
    }
    .filter(|name| !name.is_empty())
}

/// Closest function around a node, or the node itself.
fn parent_function(node: NodeId, ctx: &LintContext) -> Option<NodeId> {
    std::iter::once(node).chain(ctx.nodes().ancestor_ids(node)).find(|id| {
        match ctx.nodes().kind(*id) {
            // ESTree has other node types for functions without a body
            AstKind::Function(function) => function.body.is_some(),
            AstKind::ArrowFunctionExpression(_) => true,
            _ => false,
        }
    })
}

/// The original takes every arrow function that a call holds for an immediately invoked one.
fn is_arrow_in_call(function: NodeId, ctx: &LintContext) -> bool {
    matches!(ctx.nodes().kind(function), AstKind::ArrowFunctionExpression(_))
        && matches!(estree_nodes::parent(function, ctx).kind(), AstKind::CallExpression(_))
}

/// Whether the first reference of this name in its scope reads a parameter.
fn is_parameter(name: &str, node: NodeId, ctx: &LintContext) -> bool {
    let manager = ctx.scope_manager();
    let scope = &manager.scopes[manager.scope_of(node, ctx)];
    scope
        .references
        .iter()
        .map(|reference| &manager.references[*reference])
        .find(|reference| reference.identifier.name == name)
        .and_then(|reference| reference.resolved)
        .and_then(|variable| manager.variables[variable].defs.first())
        .is_some_and(|definition| definition.kind == DefinitionKind::Parameter)
}

/// The identifier behind `as` and `!`.
fn identifier<'a>(expression: &Expression<'a>) -> Option<(&'a str, NodeId)> {
    match expression.without_parentheses() {
        Expression::Identifier(id) => Some((id.name.as_str(), id.node_id.get())),
        Expression::TSAsExpression(cast) => identifier(&cast.expression),
        Expression::TSNonNullExpression(assertion) => identifier(&assertion.expression),
        _ => None,
    }
}

fn has_parameter_property(params: &FormalParameters, name: &str) -> bool {
    params.items.iter().any(|param| {
        param.has_modifier()
            && matches!(&param.pattern, BindingPattern::BindingIdentifier(id) if id.name == name)
    })
}

/// Notes what an assignment inside a constructor does.
fn check_constructor<'a>(
    assignment: &AssignmentExpression<'a>,
    node: NodeId,
    class: &mut Class<'a>,
    ctx: &LintContext<'a>,
) {
    let is_in_constructor = ctx.nodes().ancestors(node).any(|ancestor| {
        matches!(ancestor.kind(), AstKind::Function(function) if function.body.is_some())
            && is_constructor(estree_nodes::parent(ancestor.id(), ctx).kind())
    });
    if !is_in_constructor {
        return;
    }
    let Some(mut function) = parent_function(node, ctx) else { return };
    if is_arrow_in_call(function, ctx) {
        let Some(outer) = parent_function(estree_nodes::parent(function, ctx).id(), ctx) else {
            return;
        };
        function = outer;
    }
    let AstKind::Function(constructor) = ctx.nodes().kind(function) else { return };
    if !is_constructor(estree_nodes::parent(function, ctx).kind()) {
        return;
    }
    if let AssignmentTarget::AssignmentTargetIdentifier(left) = &assignment.left {
        if is_parameter(left.name.as_str(), left.node_id.get(), ctx) {
            class.before_unnecessary.insert(left.name.to_string());
        }
        return;
    }
    let Some(left) = this_property(&assignment.left) else { return };
    if !matches!(
        assignment.operator,
        AssignmentOperator::Assign
            | AssignmentOperator::LogicalNullish
            | AssignmentOperator::LogicalAnd
            | AssignmentOperator::LogicalOr
    ) {
        class.before_unnecessary.insert(left);
        return;
    }
    let Some((right, right_node)) = identifier(&assignment.right) else { return };
    if left != right || !is_parameter(right, right_node, ctx) {
        return;
    }
    if has_parameter_property(&constructor.params, right)
        && !class.before_unnecessary.contains(&left)
    {
        class.unnecessary.push((right, assignment.span()));
    }
}

fn is_constructor(kind: AstKind) -> bool {
    matches!(kind, AstKind::MethodDefinition(method)
        if method.kind == MethodDefinitionKind::Constructor
            && method.r#type == MethodDefinitionType::MethodDefinition)
}

/// Notes the fields that a property initializer assigns, which happens before the constructor.
fn check_property_definition(
    assignment: &AssignmentExpression,
    node: NodeId,
    class: &mut Class,
    ctx: &LintContext,
) {
    let definition = ctx.nodes().ancestors(node).find_map(|ancestor| match ancestor.kind() {
        AstKind::PropertyDefinition(property)
            if property.r#type == PropertyDefinitionType::PropertyDefinition =>
        {
            Some(property)
        }
        _ => None,
    });
    let Some(definition) = definition else { return };
    let Some(name) = this_property(&assignment.left) else { return };
    // Only an arrow function that the property calls may stand in between
    if let Some(function) = parent_function(node, ctx) {
        // With `?.` the value is the whole chain, so the original sees no call there
        let is_value = is_arrow_in_call(function, ctx)
            && matches!(
                definition.value.as_ref().map(Expression::without_parentheses),
                Some(Expression::CallExpression(call))
                    if call.node_id.get() == estree_nodes::parent(function, ctx).id()
            );
        if !is_value {
            return;
        }
    }
    class.before_constructor.insert(name);
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnnecessaryParameterPropertyAssignment>();
}
