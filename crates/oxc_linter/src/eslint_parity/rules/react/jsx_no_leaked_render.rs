use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{ConditionalExpression, Expression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::GetSpan;
use oxc_syntax::operator::LogicalOperator;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{
        source_code::is_whitespace,
        utils::react_jsx::{react_version_at_least, variable_in_context},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct JsxNoLeakedRender(Box<Config>);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Strategy {
    /// `a ? <b/> : null`
    Ternary,
    /// `!!a && <b/>`
    Coerce,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Config {
    /// The ways that are accepted. A fix uses the first.
    valid_strategies: Vec<Strategy>,
}

impl Default for Config {
    fn default() -> Self {
        Self { valid_strategies: vec![Strategy::Ternary, Strategy::Coerce] }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `&&` in JSX where its left side could be rendered.
    ///
    /// ### Why is this bad?
    ///
    /// `{count && <List />}` shows `0` when `count` is zero, and can crash React Native.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <div>{count && <List />}</div>;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <div>{count > 0 && <List />}</div>;
    /// ```
    JsxNoLeakedRender,
    react,
    correctness,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow leaked values from being rendered.",
);

/// `getIsCoerceValidNestedLogicalExpression`: whether an expression is a boolean already, as far
/// as the original can tell. `a?.b()` is not a call for it.
fn is_coerced(expression: &Expression) -> bool {
    match expression.without_parentheses() {
        Expression::LogicalExpression(logical) => {
            is_coerced(&logical.left) && is_coerced(&logical.right)
        }
        Expression::UnaryExpression(_)
        | Expression::BinaryExpression(_)
        | Expression::PrivateInExpression(_)
        | Expression::CallExpression(_) => true,
        _ => false,
    }
}

/// The operands of a chain of `&&`.
fn and_operands<'b, 'a>(expression: &'b Expression<'a>, operands: &mut Vec<&'b Expression<'a>>) {
    match expression.without_parentheses() {
        Expression::LogicalExpression(logical) if logical.operator == LogicalOperator::And => {
            and_operands(&logical.left, operands);
            and_operands(&logical.right, operands);
        }
        expression => operands.push(expression),
    }
}

/// `trimLeftNode`: drops pairs of unary operators, such as `!!`.
fn trim_double_unary<'b, 'a>(expression: &'b Expression<'a>) -> &'b Expression<'a> {
    let expression = expression.without_parentheses();
    if let Expression::UnaryExpression(outer) = expression
        && let Expression::UnaryExpression(inner) = outer.argument.without_parentheses()
    {
        return trim_double_unary(&inner.argument);
    }
    expression
}

/// Whether the nearest tokens around an expression are a pair of parentheses.
fn is_parenthesized(expression: &Expression, ctx: &LintContext) -> bool {
    let source_code = ctx.source_code();
    let span = expression.span();
    source_code.token_before(span.start).is_some_and(|token| token.kind() == Kind::LParen)
        && source_code.token_after(span.end).is_some_and(|token| token.kind() == Kind::RParen)
}

/// What the report is about: the left and right side of `&&`, or the test and first branch of a
/// ternary.
struct Leak<'b, 'a> {
    left: &'b Expression<'a>,
    right: &'b Expression<'a>,
    ternary: Option<&'b ConditionalExpression<'a>>,
}

impl Leak<'_, '_> {
    /// `ruleFixer`: the text that replaces the reported expression, if there is a fix.
    fn fixed(&self, strategy: Strategy, ctx: &LintContext) -> Option<String> {
        let text = |expression: &Expression| ctx.source_range(expression.span());
        let left = self.left.without_parentheses();
        let right = self.right.without_parentheses();
        let right_text = text(right);

        if strategy == Strategy::Ternary {
            let mut left_text = text(trim_double_unary(left)).to_string();
            if is_parenthesized(left, ctx) {
                left_text = format!("({left_text})");
            }
            return Some(format!("{left_text} ? {right_text} : null"));
        }

        // A ternary that yields `false` turns into `&&` with the other branch
        let false_branch = self.ternary.filter(|ternary| {
            matches!(
                ternary.consequent.without_parentheses(),
                Expression::BooleanLiteral(literal) if !literal.value
            )
        });
        let mut operands = vec![];
        and_operands(left, &mut operands);
        let is_test = !matches!(
            left,
            Expression::LogicalExpression(logical) if logical.operator == LogicalOperator::And
        );
        let new_left = operands
            .into_iter()
            .map(|operand| {
                let mut operand_text = text(operand).to_string();
                if is_parenthesized(operand, ctx) {
                    operand_text = format!("({operand_text})");
                }
                let negate = if false_branch.is_some() && is_test { "!" } else { "!!" };
                let negate = if is_coerced(operand) { "" } else { negate };
                format!("{negate}{operand_text}")
            })
            .collect::<Vec<_>>()
            .join(" && ");

        if let Some(ternary) = false_branch {
            let alternate = match ternary.alternate.without_parentheses() {
                Expression::Identifier(identifier) => identifier.name.as_str(),
                expression
                    if expression.is_literal()
                        && !matches!(expression, Expression::TemplateLiteral(_)) =>
                {
                    text(expression)
                }
                // The original reads `raw` and `name`, which other expressions do not have
                _ => "undefined",
            };
            return Some(
                if matches!(ternary.test.without_parentheses(), Expression::LogicalExpression(_)) {
                    format!("{new_left} ? false : {alternate}")
                } else {
                    format!("{new_left} && {alternate}")
                },
            );
        }
        match right {
            Expression::ConditionalExpression(_) | Expression::LogicalExpression(_) => {
                return Some(format!("{new_left} && ({right_text})"));
            }
            Expression::JSXElement(_) if right_text.contains('\n') => {
                let last_line = right_text.rsplit('\n').next().unwrap_or_default();
                let indent =
                    last_line.chars().position(|char| !is_whitespace(char)).unwrap_or_default();
                // The original crashes if the last line starts in one of the first two columns
                let close = " ".repeat(indent.checked_sub(2)?);
                let indent = " ".repeat(indent);
                return Some(format!("{new_left} && (\n{indent}{right_text}\n{close})"));
            }
            expression
                if expression.is_literal()
                    && !matches!(expression, Expression::TemplateLiteral(_)) =>
            {
                return None;
            }
            _ => {}
        }
        Some(format!("{new_left} && {right_text}"))
    }
}

impl Rule for JsxNoLeakedRender {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXExpressionContainer(container) = node.kind() else { return };
        let Some(expression) = container.expression.as_expression() else { return };
        let strategies = &self.0.valid_strategies;

        let (span, leak) = match expression.without_parentheses() {
            Expression::LogicalExpression(logical) if logical.operator == LogicalOperator::And => {
                let left = logical.left.without_parentheses();
                if strategies.contains(&Strategy::Coerce) {
                    if is_coerced(left) {
                        return;
                    }
                    // A variable that starts as `true` or `false` is fine
                    if let Expression::Identifier(identifier) = left {
                        let scopes = ctx.scope_manager();
                        let is_boolean = variable_in_context(
                            scopes,
                            node.id(),
                            &identifier.name,
                            ctx,
                        )
                        .and_then(|variable| scopes.variables[variable].defs.first())
                        .is_some_and(|definition| {
                            matches!(
                                ctx.nodes().kind(definition.node),
                                AstKind::VariableDeclarator(declarator) if matches!(
                                    declarator.init.as_ref().map(Expression::without_parentheses),
                                    Some(Expression::BooleanLiteral(_))
                                )
                            )
                        });
                        if is_boolean {
                            return;
                        }
                    }
                }
                // From React 18 on an empty string renders nothing
                if matches!(left, Expression::StringLiteral(literal) if literal.value.is_empty())
                    && react_version_at_least(ctx, 18, 0)
                {
                    return;
                }
                (logical.span, Leak { left: &logical.left, right: &logical.right, ternary: None })
            }
            Expression::ConditionalExpression(conditional)
                if !strategies.contains(&Strategy::Ternary) =>
            {
                let alternate = conditional.alternate.without_parentheses();
                let is_fine = match alternate {
                    Expression::NullLiteral(_) => false,
                    Expression::BooleanLiteral(literal) => literal.value,
                    Expression::JSXElement(_) => true,
                    expression => {
                        expression.is_literal()
                            && !matches!(expression, Expression::TemplateLiteral(_))
                    }
                };
                if is_fine {
                    return;
                }
                let leak = Leak {
                    left: &conditional.test,
                    right: &conditional.consequent,
                    ternary: Some(conditional),
                };
                (conditional.span, leak)
            }
            _ => return,
        };

        let diagnostic = OxcDiagnostic::warn(
            "Potential leaked value that might cause unintentionally rendered values or rendering crashes",
        )
        .with_label(span);
        // The original crashes with an empty list of strategies
        match strategies.first().and_then(|strategy| leak.fixed(*strategy, ctx)) {
            Some(fixed) => {
                ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(span, fixed));
            }
            None => ctx.diagnostic(diagnostic),
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxNoLeakedRender>();
}
