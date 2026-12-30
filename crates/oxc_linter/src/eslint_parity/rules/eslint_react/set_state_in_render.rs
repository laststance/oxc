use oxc_ast::{
    AstKind,
    ast::{ArrayPattern, BindingPattern, CallExpression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        eslint_react::{
            NameMatcher, Settings, ancestors, callee_name, enclosing_function, expression_kind,
            function_body, function_id, identifier_name, is_component_wrapper_callback,
            is_hook_name, is_same_node, is_strict_component_name, parent, text_of,
            unwrap_expression,
        },
        eslint_react_values::resolve_origin,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct SetStateInRender;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows calls of a state setter that run on every render of a component or Hook.
    ///
    /// ### Why is this bad?
    ///
    /// Setting state makes React render again. If every render does it, this never ends, and React stops
    /// with the error "Too many re-renders".
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function Counter() {
    ///   const [count, setCount] = useState(0);
    ///   setCount(count + 1);
    ///   return <p>{count}</p>;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function Counter() {
    ///   const [count, setCount] = useState(0);
    ///   return <button onClick={() => setCount(count + 1)}>{count}</button>;
    /// }
    /// ```
    SetStateInRender,
    eslint_react,
    correctness,
    alias = "x-set-state-in-render",
    version = "1.100.0",
    short_description = "Disallow setting state on every render.",
);

/// `isUseStateLikeCall`: a call of `useState`, or of a Hook that the settings name.
fn is_use_state_call(call: &CallExpression<'_>, additional: &NameMatcher<'_>) -> bool {
    callee_name(&call.callee).is_some_and(|name| name == "useState" || additional.is_match(name))
}

/// Whether a function is a component or a Hook by its name, or the callback of `memo`.
fn is_component_or_hook<'a>(function: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
    let Some(id) = function_id(function, ctx) else {
        return is_component_wrapper_callback(function, ctx);
    };
    let name = identifier_name(id.node).or_else(|| match id.node {
        AstKind::StaticMemberExpression(it) => Some(it.property.name.as_str()),
        AstKind::ComputedMemberExpression(it) => identifier_name(expression_kind(&it.expression)),
        _ => None,
    });
    name.is_some_and(|name| is_strict_component_name(name) || is_hook_name(name))
}

/// Whether a name first stands at the second place of a pattern, like the setter of a state.
fn is_second_element(pattern: &ArrayPattern<'_>, name: &str) -> bool {
    pattern.elements.iter().position(|element| {
        matches!(element.as_binding_pattern(), Some(BindingPattern::BindingIdentifier(id))
            if id.name == name)
    }) == Some(1)
}

/// `isSetStateId`: whether an identifier is the setter of a state.
fn is_setter<'a>(id: AstKind<'a>, additional: &NameMatcher<'_>, ctx: &LintContext<'a>) -> bool {
    let Some(name) = identifier_name(id) else { return false };
    let Some(origin @ AstKind::CallExpression(call)) = resolve_origin(id, ctx) else {
        return false;
    };
    is_use_state_call(call, additional)
        && matches!(parent(origin, ctx), AstKind::VariableDeclarator(declarator)
            if matches!(&declarator.id, BindingPattern::ArrayPattern(pattern)
                if is_second_element(pattern, name)))
}

/// Whether a node only runs under a condition of the function around it.
fn is_conditional<'a>(node: AstKind<'a>, function: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
    ancestors(node, ctx).take_while(|above| !is_same_node(*above, function)).any(|above| {
        matches!(
            above,
            AstKind::IfStatement(_)
                | AstKind::ConditionalExpression(_)
                | AstKind::LogicalExpression(_)
                | AstKind::SwitchStatement(_)
                | AstKind::SwitchCase(_)
        )
    })
}

/// Whether a `return` before a node may end the function, unless it is part of the last statement.
fn is_behind_return<'a>(node: AstKind<'a>, function: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
    let Some(last) = function_body(function).and_then(|body| body.statements.last()) else {
        return false;
    };
    ctx.nodes().iter().any(|other| {
        matches!(other.kind(), AstKind::ReturnStatement(it)
            if it.span.start < node.span().start
                && function.span().contains_inclusive(it.span)
                && !last.span().contains_inclusive(it.span))
            && enclosing_function(other.kind(), ctx).is_some_and(|it| is_same_node(it, function))
    })
}

impl Rule for SetStateInRender {
    fn run_once(&self, ctx: &LintContext<'_>) {
        let settings = Settings::from_context(ctx);
        let additional = settings.additional_state_hooks.matcher();
        for node in ctx.nodes() {
            let AstKind::CallExpression(call) = node.kind() else { continue };
            let callee = unwrap_expression(&call.callee);
            if is_use_state_call(call, &additional) || !is_setter(callee, &additional, ctx) {
                continue;
            }
            let Some(function) = enclosing_function(node.kind(), ctx) else { continue };
            if !is_component_or_hook(function, ctx)
                || is_conditional(node.kind(), function, ctx)
                || is_behind_return(node.kind(), function, ctx)
            {
                continue;
            }
            ctx.diagnostic(
                OxcDiagnostic::warn(format!(
                    "Do not call the 'set' function '{}' unconditionally during render. This will trigger an infinite render loop.",
                    text_of(callee, ctx)
                ))
                .with_label(call.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<SetStateInRender>();
}
