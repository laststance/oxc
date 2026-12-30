use rustc_hash::FxHashSet;

use oxc_ast::{
    AstKind,
    ast::{
        ArrayExpressionElement, ArrowFunctionBody, ChainElement, Expression, JSXAttributeItem,
        JSXAttributeValue, ObjectPropertyKind, Statement,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::laststance_react_next::{
        hook_variable, identifier_key, intrinsic_element_props, is_intrinsic_name,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoDeoptUseMemo;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a `useMemo` result on an intrinsic element, directly or inside a new inline
    /// handler.
    ///
    /// ### Why is this bad?
    ///
    /// An element such as `div` does not skip renders, so the memoized value buys nothing.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// const style = useMemo(() => ({ color }), [color]);
    /// <div style={style} />;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// const style = useMemo(() => ({ color }), [color]);
    /// <Chart style={style} />;
    /// ```
    NoDeoptUseMemo,
    laststance_react_next,
    perf,
    version = "1.100.0",
    short_description = "Disallow `useMemo` results that no memoized component receives.",
);

impl Rule for NoDeoptUseMemo {
    fn run_once(&self, ctx: &LintContext) {
        // Names are collected in source order, so a use before the declaration is not seen
        let mut names: FxHashSet<&str> = FxHashSet::default();
        for node in ctx.nodes() {
            match node.kind() {
                AstKind::VariableDeclarator(declarator) => {
                    names.extend(hook_variable(declarator, "useMemo"));
                }
                AstKind::JSXOpeningElement(element) if is_intrinsic_name(&element.name) => {
                    for attribute in &element.attributes {
                        check_attribute(attribute, &names, ctx);
                    }
                }
                AstKind::CallExpression(call) => {
                    let Some(props) = intrinsic_element_props(call) else { continue };
                    for property in &props.properties {
                        match property {
                            ObjectPropertyKind::SpreadProperty(spread) => {
                                if let Some(name) = memo_name(&spread.argument, &names) {
                                    report_passed(name, spread.span, ctx);
                                }
                            }
                            ObjectPropertyKind::ObjectProperty(property)
                                if identifier_key(&property.key).is_some() =>
                            {
                                // ESTree starts the value inside its parentheses
                                let span = property.value.without_parentheses().span();
                                check_value(&property.value, span, &names, ctx);
                            }
                            ObjectPropertyKind::MethodProperty(property)
                                if identifier_key(&property.key).is_some() =>
                            {
                                // ESTree holds a method as a function expression
                                let body = property.value.body.iter();
                                let found = body
                                    .flat_map(|body| &body.statements)
                                    .find_map(|statement| in_statement(statement, &names));
                                if let Some(name) = found {
                                    report_inline(name, property.value.span, ctx);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

fn check_attribute<'a>(
    attribute: &JSXAttributeItem<'a>,
    names: &FxHashSet<&str>,
    ctx: &LintContext<'a>,
) {
    match attribute {
        JSXAttributeItem::SpreadAttribute(spread) => {
            if let Some(name) = memo_name(&spread.argument, names) {
                report_passed(name, spread.span, ctx);
            }
        }
        JSXAttributeItem::Attribute(attribute) => {
            let Some(JSXAttributeValue::ExpressionContainer(container)) = &attribute.value else {
                return;
            };
            if let Some(expression) = container.expression.as_expression() {
                check_value(expression, container.span, names, ctx);
            }
        }
    }
}

/// Reports a memoized value that is passed on, or used by a new inline function.
fn check_value<'a>(
    value: &Expression<'a>,
    span: Span,
    names: &FxHashSet<&str>,
    ctx: &LintContext<'a>,
) {
    if let Some(name) = memo_name(value, names) {
        report_passed(name, span, ctx);
    } else if matches!(
        value.without_parentheses(),
        Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_)
    ) && let Some(name) = touched(value, names)
    {
        report_inline(name, span, ctx);
    }
}

/// `getMemoIdentifierFromExpression`: `name`, `name.a.b` or `name?.a` for a memoized name.
fn memo_name<'a>(expression: &Expression<'a>, names: &FxHashSet<&str>) -> Option<&'a str> {
    match expression.without_parentheses() {
        Expression::Identifier(identifier) => {
            names.contains(identifier.name.as_str()).then(|| identifier.name.as_str())
        }
        Expression::ChainExpression(chain) => match &chain.expression {
            ChainElement::ComputedMemberExpression(member) => memo_name(&member.object, names),
            ChainElement::StaticMemberExpression(member) => memo_name(&member.object, names),
            ChainElement::PrivateFieldExpression(member) => memo_name(&member.object, names),
            _ => None,
        },
        expression => memo_name(expression.as_member_expression()?.object(), names),
    }
}

/// `findTouchedUseMemoName`: the first memoized name that an inline function reads.
///
/// Only the node types that the original lists are entered.
fn touched<'a>(expression: &Expression<'a>, names: &FxHashSet<&str>) -> Option<&'a str> {
    match expression.without_parentheses() {
        Expression::Identifier(identifier) => {
            names.contains(identifier.name.as_str()).then(|| identifier.name.as_str())
        }
        Expression::CallExpression(call) => touched(&call.callee, names).or_else(|| {
            call.arguments
                .iter()
                .find_map(|argument| touched(argument.as_expression()?, names))
        }),
        Expression::ObjectExpression(object) => {
            object.properties.iter().find_map(|property| match property {
                ObjectPropertyKind::ObjectProperty(property) => touched(&property.value, names),
                ObjectPropertyKind::MethodProperty(property) => property
                    .value
                    .body
                    .iter()
                    .flat_map(|body| &body.statements)
                    .find_map(|statement| in_statement(statement, names)),
                ObjectPropertyKind::SpreadProperty(spread) => touched(&spread.argument, names),
            })
        }
        Expression::ArrayExpression(array) => array.elements.iter().find_map(|element| {
            match element {
                ArrayExpressionElement::SpreadElement(_) => None,
                element => touched(element.as_expression()?, names),
            }
        }),
        Expression::LogicalExpression(logical) => {
            touched(&logical.left, names).or_else(|| touched(&logical.right, names))
        }
        Expression::BinaryExpression(binary) => {
            touched(&binary.left, names).or_else(|| touched(&binary.right, names))
        }
        // `#name in object`, a binary expression in ESTree
        Expression::PrivateInExpression(binary) => touched(&binary.right, names),
        Expression::ComputedMemberExpression(member) => {
            touched(&member.object, names).or_else(|| touched(&member.expression, names))
        }
        Expression::StaticMemberExpression(member) => touched(&member.object, names),
        Expression::PrivateFieldExpression(member) => touched(&member.object, names),
        Expression::ArrowFunctionExpression(arrow) => match &arrow.body {
            ArrowFunctionBody::FunctionBody(body) => {
                body.statements.iter().find_map(|statement| in_statement(statement, names))
            }
            body => touched(body.as_expression()?, names),
        },
        Expression::FunctionExpression(function) => function
            .body
            .as_ref()?
            .statements
            .iter()
            .find_map(|statement| in_statement(statement, names)),
        // The original reads `left` and `right` of `a ? b : c`, which has neither
        _ => None,
    }
}

fn in_statement<'a>(statement: &Statement<'a>, names: &FxHashSet<&str>) -> Option<&'a str> {
    match statement {
        Statement::BlockStatement(block) => {
            block.body.iter().find_map(|statement| in_statement(statement, names))
        }
        Statement::ExpressionStatement(statement) => touched(&statement.expression, names),
        Statement::ReturnStatement(statement) => touched(statement.argument.as_ref()?, names),
        Statement::IfStatement(statement) => in_statement(&statement.consequent, names)
            .or_else(|| in_statement(statement.alternate.as_ref()?, names)),
        Statement::VariableDeclaration(declaration) => declaration
            .declarations
            .iter()
            .find_map(|declarator| touched(declarator.init.as_ref()?, names)),
        _ => None,
    }
}

fn report_passed(name: &str, span: Span, ctx: &LintContext<'_>) {
    ctx.diagnostic(
        OxcDiagnostic::warn(format!(
            "Avoid passing a useMemo result \"{name}\" to an intrinsic element. useMemo is intended to stabilize values for memoized components or expensive computations, so inline them here instead."
        ))
        .with_label(span),
    );
}

fn report_inline(name: &str, span: Span, ctx: &LintContext<'_>) {
    ctx.diagnostic(
        OxcDiagnostic::warn(format!(
            "Avoid touching a useMemo result \"{name}\" from a newly created inline handler; this defeats its referential stability. Pass the memoized value directly to a memoized component or inline the logic."
        ))
        .with_label(span),
    );
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoDeoptUseMemo>();
}
