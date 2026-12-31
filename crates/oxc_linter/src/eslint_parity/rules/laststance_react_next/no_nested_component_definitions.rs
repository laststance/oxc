use rustc_hash::FxHashSet;

use oxc_ast::{
    AstKind,
    ast::{
        ArrowFunctionBody, AssignmentTarget, CallExpression, Class, Expression, FunctionBody,
        FunctionType,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        eslint_react::is_component_name,
        laststance_react_next::{
            estree_parent, function_id, return_arguments, static_callee, unchained_callee_name,
        },
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoNestedComponentDefinitions;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a component that is defined inside another component.
    ///
    /// ### Why is this bad?
    ///
    /// Every render of the outer one makes a new component type, so React throws away the state
    /// and DOM of the inner one.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function List() {
    ///   const Item = () => <li />;
    ///   return <ul><Item /></ul>;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// const Item = () => <li />;
    /// function List() {
    ///   return <ul><Item /></ul>;
    /// }
    /// ```
    NoNestedComponentDefinitions,
    laststance_react_next,
    correctness,
    version = "1.100.0",
    short_description = "Disallow component definitions inside other components.",
);

impl Rule for NoNestedComponentDefinitions {
    fn run_once(&self, ctx: &LintContext) {
        let mut components: Vec<(NodeId, Span)> = Vec::new();
        for node in ctx.nodes() {
            match node.kind() {
                AstKind::Function(function)
                    if matches!(
                        function.r#type,
                        FunctionType::FunctionDeclaration | FunctionType::FunctionExpression
                    ) =>
                {
                    if function.body.as_deref().is_some_and(body_returns_jsx_like)
                        && is_named_component(node.id(), ctx)
                    {
                        components.push((node.id(), function.span));
                    }
                }
                AstKind::ArrowFunctionExpression(arrow) => {
                    if arrow_returns_jsx_like(&arrow.body) && is_named_component(node.id(), ctx) {
                        components.push((node.id(), arrow.span));
                    }
                }
                AstKind::Class(class) => {
                    if is_class_component(class) && is_named_component(node.id(), ctx) {
                        components.push((node.id(), class.span));
                    }
                }
                AstKind::VariableDeclarator(declarator) => {
                    if let Some(name) = declarator.id.get_identifier_name()
                        && let Some(init) = &declarator.init
                        && let Some(call) = wrapper_component(&name, init)
                    {
                        components.push((call.node_id.get(), call.span));
                    }
                }
                AstKind::AssignmentExpression(assignment) => {
                    if assignment.operator.is_assign()
                        && let AssignmentTarget::AssignmentTargetIdentifier(target) =
                            &assignment.left
                        && let Some(call) = wrapper_component(&target.name, &assignment.right)
                    {
                        components.push((call.node_id.get(), call.span));
                    }
                }
                _ => {}
            }
        }
        let ids: FxHashSet<NodeId> = components.iter().map(|(id, _)| *id).collect();
        for (id, span) in components {
            if ctx.nodes().ancestor_ids(id).any(|ancestor| ids.contains(&ancestor)) {
                ctx.diagnostic(
                    OxcDiagnostic::warn(
                        "Do not nest component definitions inside other components. Move it to the top level.",
                    )
                    .with_label(span),
                );
            }
        }
    }
}

/// Whether a function or class has a component name and is not the argument of a wrapper.
fn is_named_component(node_id: NodeId, ctx: &LintContext<'_>) -> bool {
    // A class with a superclass keeps its own name, so `function_id` covers both
    if !function_id(node_id, ctx).and_then(|id| id.name).is_some_and(is_component_name) {
        return false;
    }
    let (parent_id, child) = estree_parent(node_id, ctx);
    !matches!(ctx.nodes().kind(parent_id), AstKind::CallExpression(call)
        if is_wrapper(call) && call.arguments.first().is_some_and(|first| first.span() == child))
}

/// `memo`, `forwardRef` and `useCallback`, bare or as a property.
fn is_wrapper(call: &CallExpression<'_>) -> bool {
    matches!(unchained_callee_name(&call.callee), Some("memo" | "forwardRef" | "useCallback"))
}

/// The wrapper call that makes a component, as in `const Name = memo(() => <div />)`.
fn wrapper_component<'a, 'b>(
    name: &str,
    value: &'b Expression<'a>,
) -> Option<&'b CallExpression<'a>> {
    let Expression::CallExpression(call) = value.without_parentheses() else { return None };
    if !is_wrapper(call) || !is_component_name(name) {
        return None;
    }
    let returns = match call.arguments.first()?.as_expression()?.without_parentheses() {
        Expression::ArrowFunctionExpression(arrow) => arrow_returns_jsx_like(&arrow.body),
        Expression::FunctionExpression(function) => {
            function.body.as_deref().is_some_and(body_returns_jsx_like)
        }
        _ => false,
    };
    returns.then_some(call)
}

fn arrow_returns_jsx_like(body: &ArrowFunctionBody<'_>) -> bool {
    match body {
        ArrowFunctionBody::FunctionBody(body) => body_returns_jsx_like(body),
        body => body.as_expression().is_some_and(is_jsx_like),
    }
}

fn body_returns_jsx_like(body: &FunctionBody<'_>) -> bool {
    return_arguments(body).into_iter().any(is_jsx_like)
}

/// JSX, `createElement(...)` or `React.createElement(...)`.
fn is_jsx_like(expression: &Expression<'_>) -> bool {
    match expression.without_parentheses() {
        Expression::JSXElement(_) | Expression::JSXFragment(_) => true,
        Expression::CallExpression(call) => match call.callee.without_parentheses() {
            Expression::Identifier(callee) => callee.name == "createElement",
            _ => {
                unchained_callee_name(&call.callee) == Some("createElement")
                    && is_member_of_react(&call.callee)
            }
        },
        _ => false,
    }
}

/// Whether a callee is `React.name`, also written as `(React?.name)`.
fn is_member_of_react(callee: &Expression<'_>) -> bool {
    static_callee(callee).is_some_and(|member| {
        matches!(member.object.without_parentheses(), Expression::Identifier(object) if object.name == "React")
    })
}

/// Whether a class extends `Component`, `PureComponent` or their `React.` forms.
fn is_class_component(class: &Class<'_>) -> bool {
    let Some(heritage) = &class.heritage else { return false };
    let name = match heritage.expression.without_parentheses() {
        Expression::Identifier(identifier) => identifier.name.as_str(),
        Expression::StaticMemberExpression(member) if matches!(member.object.without_parentheses(), Expression::Identifier(object) if object.name == "React") => {
            member.property.name.as_str()
        }
        _ => return false,
    };
    matches!(name, "Component" | "PureComponent")
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoNestedComponentDefinitions>();
}
