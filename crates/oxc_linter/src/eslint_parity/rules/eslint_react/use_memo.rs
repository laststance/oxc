use oxc_ast::{
    AstKind,
    ast::{ArrowFunctionBody, BindingPattern, CallExpression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::{ContextHost, LintContext},
    eslint_parity::utils::{
        eslint_react::{
            Param, argument_kind, climb_type_expressions, enclosing_function, identifier_name,
            is_api_call, is_function, is_same_node, params, unwrap,
        },
        eslint_react_values::{find_variable, return_expressions, written_targets},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct UseMemo;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Checks calls of `useMemo`: something uses the result, and the callback takes no parameters, is
    /// neither async nor a generator, assigns no variable from outside, and returns a value.
    ///
    /// ### Why is this bad?
    ///
    /// `useMemo` keeps a value between renders. React may run the callback again at any time or not at
    /// all, so it must do nothing else than compute that value.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function List({ items }) {
    ///   const sorted = useMemo(() => {
    ///     items.toSorted();
    ///   }, [items]);
    ///   return <p>{sorted}</p>;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function List({ items }) {
    ///   const sorted = useMemo(() => items.toSorted(), [items]);
    ///   return <p>{sorted}</p>;
    /// }
    /// ```
    UseMemo,
    eslint_react,
    correctness,
    alias = "x-use-memo",
    version = "1.100.0",
    short_description = "Validate the usage of `useMemo`.",
);

/// Whether something around a call does something with its result.
fn is_result_used<'a>(call: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
    let (_, parent) = climb_type_expressions(call, ctx);
    matches!(
        parent,
        AstKind::VariableDeclarator(_)
            | AstKind::AssignmentExpression(_)
            | AstKind::AssignmentPattern(_)
            | AstKind::AssignmentTargetWithDefault(_)
            | AstKind::FormalParameter(_)
            | AstKind::ObjectProperty(_)
            | AstKind::BindingProperty(_)
            | AstKind::AssignmentTargetPropertyIdentifier(_)
            | AstKind::AssignmentTargetPropertyProperty(_)
            | AstKind::ReturnStatement(_)
            | AstKind::JSXExpressionContainer(_)
            | AstKind::CallExpression(_)
            | AstKind::NewExpression(_)
            | AstKind::ArrayExpression(_)
            | AstKind::ConditionalExpression(_)
            | AstKind::LogicalExpression(_)
            | AstKind::SequenceExpression(_)
            | AstKind::SpreadElement(_)
            | AstKind::TemplateLiteral(_)
            | AstKind::BinaryExpression(_)
            | AstKind::PrivateInExpression(_)
            | AstKind::UnaryExpression(_)
            | AstKind::StaticMemberExpression(_)
            | AstKind::ComputedMemberExpression(_)
            | AstKind::PrivateFieldExpression(_)
            | AstKind::TaggedTemplateExpression(_)
            | AstKind::ChainExpression(_)
            | AstKind::ArrowFunctionExpression(_)
            | AstKind::ForOfStatement(_)
            | AstKind::ForInStatement(_)
    )
}

/// `isOuterVariable`: whether a target is a variable that the callback does not declare.
fn is_outer_variable<'a>(
    target: AstKind<'a>,
    callback: AstKind<'a>,
    ctx: &LintContext<'a>,
) -> bool {
    let Some(name) = identifier_name(target) else { return false };
    let Some(variable) = find_variable(name, target, ctx) else { return true };
    let scopes = ctx.scope_manager();
    let mut scope = Some(variable.scope);
    while let Some(index) = scope {
        if scopes.scopes[index].block == callback.node_id() {
            return variable.defs.is_empty();
        }
        scope = scopes.scopes[index].upper;
    }
    true
}

fn check_call<'a>(call: &'a CallExpression<'a>, ctx: &LintContext<'a>) {
    let report = |span: Span, message: &'static str| {
        ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
    };
    if !is_result_used(AstKind::CallExpression(call), ctx) {
        report(
            call.span,
            "useMemo() result is unused.\n\nThis useMemo() value is unused. useMemo() is for computing and caching values, not for arbitrary side effects.",
        );
        return;
    }
    let Some(argument) = call.arguments.first().map(argument_kind) else { return };
    let callback = unwrap(argument);
    let (is_special, has_block) = match callback {
        _ if !is_function(callback) => return,
        AstKind::Function(it) => (it.r#async || it.generator, true),
        AstKind::ArrowFunctionExpression(it) => {
            (it.r#async, matches!(it.body, ArrowFunctionBody::FunctionBody(_)))
        }
        _ => return,
    };
    if let Some(first) = params(callback).next() {
        let is_name = matches!(first, Param::This(_))
            || first.plain_pattern().is_some_and(BindingPattern::is_binding_identifier);
        report(
            if is_name { first.span() } else { callback.span() },
            "useMemo() callbacks may not accept parameters.\n\nuseMemo() callbacks are called by React to cache calculations across re-renders. They should not take parameters. Instead, directly reference the props, state, or local variables needed for the computation.",
        );
    }
    if is_special {
        report(
            callback.span(),
            "useMemo() callbacks may not be async or generator functions.\n\nuseMemo() callbacks are called once and must synchronously return a value.",
        );
    }
    let written = ctx
        .nodes()
        .iter()
        .map(AstNode::kind)
        .filter(|node| callback.span().contains_inclusive(node.span()))
        .flat_map(|node| written_targets(node, ctx).into_iter().map(move |target| (node, target)));
    for (node, target) in written {
        let is_own = enclosing_function(node, ctx).is_some_and(|it| is_same_node(it, callback));
        if is_own && is_outer_variable(target, callback, ctx) {
            report(
                target.span(),
                "useMemo() callbacks may not reassign variables declared outside of the callback.\n\nuseMemo() callbacks must be pure functions and cannot reassign variables defined outside of the callback function.",
            );
        }
    }
    if has_block && return_expressions(callback, ctx).is_empty() {
        report(
            argument.span(),
            "useMemo() callbacks must return a value.\n\nThis useMemo() callback doesn't return a value. useMemo() is for computing and caching values, not for arbitrary side effects.",
        );
    }
}

impl Rule for UseMemo {
    fn run_once(&self, ctx: &LintContext<'_>) {
        for node in ctx.nodes() {
            if let AstKind::CallExpression(call) = node.kind()
                && is_api_call(node.kind(), "useMemo", ctx)
            {
                check_call(call, ctx);
            }
        }
    }

    fn should_run(&self, ctx: &ContextHost) -> bool {
        ctx.source_text().contains("useMemo")
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<UseMemo>();
}
