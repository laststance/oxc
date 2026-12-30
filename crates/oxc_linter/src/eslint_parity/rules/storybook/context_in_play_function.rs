use oxc_ast::{
    AstKind,
    ast::{
        Argument, ArrowFunctionExpression, BindingPattern, CallExpression, Expression,
        MemberExpression, ObjectPropertyKind,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::storybook::identifier_key_name,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct ContextInPlayFunction;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires the call of another story's `play` function to pass the context on.
    ///
    /// ### Why is this bad?
    ///
    /// The other function needs `canvasElement`, `args` and the rest of the context to run.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// Second.play = async () => {
    ///   await First.play();
    /// };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// Second.play = async (context) => {
    ///   await First.play(context);
    /// };
    /// ```
    ContextInPlayFunction,
    storybook,
    correctness,
    version = "1.100.0",
    short_description = "Require a context when calling another story's `play`.",
);

impl Rule for ContextInPlayFunction {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::CallExpression(call) = node.kind() else { return };
        if !calls_play(call) || passes_context(call, node, ctx) {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn("Pass a context when invoking play function of another story")
                .with_label(call.span),
        );
    }
}

/// `x.play()` or `x.play!()`.
fn calls_play(call: &CallExpression<'_>) -> bool {
    let mut callee = call.callee.without_parentheses();
    if let Expression::TSNonNullExpression(wrapper) = callee {
        callee = wrapper.expression.without_parentheses();
    }
    match callee.as_member_expression() {
        Some(MemberExpression::StaticMemberExpression(member)) => member.property.name == "play",
        Some(MemberExpression::ComputedMemberExpression(member)) => {
            matches!(member.expression.without_parentheses(), Expression::Identifier(property)
                if property.name == "play")
        }
        _ => false,
    }
}

/// Whether the first argument is, or spreads, the context of the arrow function around the call.
fn passes_context<'a>(
    call: &CallExpression<'a>,
    node: &AstNode<'a>,
    ctx: &LintContext<'a>,
) -> bool {
    let Some(first) = call.arguments.first().and_then(Argument::as_expression) else {
        // A spread argument is no context either
        return false;
    };
    // Only arrow functions count, and only the nearest one
    let arrow = ctx.nodes().ancestor_kinds(node.id()).find_map(|kind| match kind {
        AstKind::ArrowFunctionExpression(arrow) => Some(arrow),
        _ => None,
    });
    let Some(name) = arrow.and_then(context_name) else { return false };
    match first.without_parentheses() {
        Expression::Identifier(argument) => call.arguments.len() == 1 && argument.name == name,
        Expression::ObjectExpression(object) => object.properties.iter().any(|property| {
            matches!(property, ObjectPropertyKind::SpreadProperty(spread)
                if matches!(spread.argument.without_parentheses(), Expression::Identifier(argument)
                    if argument.name == name))
        }),
        _ => false,
    }
}

/// The name that stands for the context in the first parameter.
fn context_name<'a>(arrow: &ArrowFunctionExpression<'a>) -> Option<&'a str> {
    let param = arrow.params.items.first()?;
    if param.initializer.is_some() {
        return None;
    }
    match &param.pattern {
        BindingPattern::BindingIdentifier(identifier) => Some(identifier.name.as_str()),
        BindingPattern::ObjectPattern(pattern) => {
            if pattern
                .properties
                .iter()
                .any(|property| identifier_key_name(&property.key) == Some("context"))
            {
                return Some("context");
            }
            match &pattern.rest.as_ref()?.argument {
                BindingPattern::BindingIdentifier(identifier) => Some(identifier.name.as_str()),
                _ => None,
            }
        }
        _ => None,
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ContextInPlayFunction>();
}
