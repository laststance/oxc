use rustc_hash::FxHashSet;

use oxc_ast::{
    AstKind,
    ast::{
        ArrowFunctionBody, Expression, JSXAttributeItem, JSXAttributeValue, ObjectPropertyKind,
        Statement,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::utils::laststance_react_next::{
        hook_variable, identifier_key, intrinsic_element_props, is_intrinsic_name,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoDeoptUseCallback;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a `useCallback` function on an intrinsic element, directly or called by a new
    /// inline handler.
    ///
    /// ### Why is this bad?
    ///
    /// An element such as `div` does not skip renders, so the stable function buys nothing.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// const onClick = useCallback(() => open(), []);
    /// <button onClick={onClick} />;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <button onClick={() => open()} />;
    /// ```
    NoDeoptUseCallback,
    laststance_react_next,
    perf,
    version = "1.100.0",
    short_description = "Disallow `useCallback` functions that no memoized component receives.",
);

/// How a stable function reaches an intrinsic element.
enum Use<'a> {
    Passed(&'a str),
    Called(&'a str),
}

impl Rule for NoDeoptUseCallback {
    fn run_once(&self, ctx: &LintContext) {
        // Names are collected in source order, so a use before the declaration is not seen
        let mut names: FxHashSet<&str> = FxHashSet::default();
        for node in ctx.nodes() {
            match node.kind() {
                AstKind::VariableDeclarator(declarator) => {
                    names.extend(hook_variable(declarator, "useCallback"));
                }
                AstKind::JSXOpeningElement(element) if is_intrinsic_name(&element.name) => {
                    for attribute in &element.attributes {
                        let JSXAttributeItem::Attribute(attribute) = attribute else { continue };
                        let Some(JSXAttributeValue::ExpressionContainer(container)) =
                            &attribute.value
                        else {
                            continue;
                        };
                        if let Some(expression) = container.expression.as_expression() {
                            report(find_use(expression, &names), attribute.span, ctx);
                        }
                    }
                }
                AstKind::CallExpression(call) => {
                    let Some(props) = intrinsic_element_props(call) else { continue };
                    for property in &props.properties {
                        // A method is a function expression, whose body the original skips
                        if let ObjectPropertyKind::ObjectProperty(property) = property
                            && identifier_key(&property.key).is_some()
                        {
                            report(find_use(&property.value, &names), property.span, ctx);
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

fn find_use<'a>(value: &Expression<'a>, names: &FxHashSet<&str>) -> Option<Use<'a>> {
    match value.without_parentheses() {
        Expression::Identifier(identifier) => {
            names.contains(identifier.name.as_str()).then(|| Use::Passed(identifier.name.as_str()))
        }
        value @ Expression::ArrowFunctionExpression(_) => called(value, names).map(Use::Called),
        _ => None,
    }
}

/// `findCalledUseCallbackNameFromFunction`: the first stable function that is called.
///
/// Only the node types that the original lists are entered, so `function () {}` never counts.
fn called<'a>(expression: &Expression<'a>, names: &FxHashSet<&str>) -> Option<&'a str> {
    match expression.without_parentheses() {
        Expression::CallExpression(call) => match call.callee.without_parentheses() {
            Expression::Identifier(callee) if names.contains(callee.name.as_str()) => {
                Some(callee.name.as_str())
            }
            _ => call
                .arguments
                .iter()
                .find_map(|argument| called(argument.as_expression()?, names)),
        },
        Expression::ArrowFunctionExpression(arrow) => match &arrow.body {
            ArrowFunctionBody::FunctionBody(body) => {
                body.statements.iter().find_map(|statement| in_statement(statement, names))
            }
            body => called(body.as_expression()?, names),
        },
        Expression::ConditionalExpression(conditional) => {
            called(&conditional.consequent, names)
                .or_else(|| called(&conditional.alternate, names))
        }
        Expression::LogicalExpression(logical) => {
            called(&logical.left, names).or_else(|| called(&logical.right, names))
        }
        Expression::BinaryExpression(binary) => {
            called(&binary.left, names).or_else(|| called(&binary.right, names))
        }
        // `#name in object`, a binary expression in ESTree
        Expression::PrivateInExpression(binary) => called(&binary.right, names),
        Expression::SequenceExpression(sequence) => {
            sequence.expressions.iter().find_map(|expression| called(expression, names))
        }
        _ => None,
    }
}

fn in_statement<'a>(statement: &Statement<'a>, names: &FxHashSet<&str>) -> Option<&'a str> {
    match statement {
        Statement::BlockStatement(block) => {
            block.body.iter().find_map(|statement| in_statement(statement, names))
        }
        Statement::ExpressionStatement(statement) => called(&statement.expression, names),
        Statement::ReturnStatement(statement) => called(statement.argument.as_ref()?, names),
        Statement::IfStatement(statement) => in_statement(&statement.consequent, names)
            .or_else(|| in_statement(statement.alternate.as_ref()?, names)),
        Statement::VariableDeclaration(declaration) => declaration
            .declarations
            .iter()
            .find_map(|declarator| called(declarator.init.as_ref()?, names)),
        _ => None,
    }
}

fn report(found: Option<Use<'_>>, span: Span, ctx: &LintContext<'_>) {
    let message = match found {
        Some(Use::Passed(name)) => format!(
            "Avoid passing a useCallback-wrapped function \"{name}\" to an intrinsic element. useCallback is intended to stabilize function props for memoized components to prevent unnecessary re-renders. Prefer an inline handler or plain function instead."
        ),
        Some(Use::Called(name)) => format!(
            "Avoid calling a useCallback-wrapped function \"{name}\" from a newly created inline handler; this defeats its referential stability. Pass the stabilized function to a memoized component, or inline the logic without useCallback."
        ),
        None => return,
    };
    ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoDeoptUseCallback>();
}
