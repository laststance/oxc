use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{BinaryOperator, ConditionalExpression, Expression, LogicalOperator, UnaryOperator},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        eslint_a::precedence_of,
        eslint_blocks::{can_tokens_be_adjacent, is_parenthesised, parenthesised_span},
        estree_nodes::identifier_name,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoUnneededTernary(Config);

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Whether to allow `a ? a : b`, which `a || b` can replace.
    default_assignment: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { default_assignment: true }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a conditional operator where a shorter expression gives the same value.
    ///
    /// ### Why is this bad?
    ///
    /// `a ? true : false` makes a reader check two values that say nothing new.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const isYes = answer === 1 ? true : false;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const isYes = answer === 1;
    /// ```
    NoUnneededTernary,
    eslint,
    suspicious,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow ternary operators when simpler alternatives exist.",
);

/// `astUtils.getPrecedence` of `||` and of `!`.
const OR_PRECEDENCE: i8 = 4;
const UNARY_PRECEDENCE: i8 = 16;

fn boolean_value(expression: &Expression) -> Option<bool> {
    match expression.without_parentheses() {
        Expression::BooleanLiteral(literal) => Some(literal.value),
        _ => None,
    }
}

/// Whether the expression is always `true` or `false`.
fn is_boolean_expression(expression: &Expression) -> bool {
    match expression {
        Expression::BinaryExpression(binary) => {
            binary.operator.is_equality()
                || binary.operator.is_compare()
                || binary.operator.is_relational()
        }
        // `#a in b`
        Expression::PrivateInExpression(_) => true,
        Expression::UnaryExpression(unary) => unary.operator == UnaryOperator::LogicalNot,
        _ => false,
    }
}

/// The operator that gives the other answer. `<` has none, because of `NaN`.
fn inverse(operator: BinaryOperator) -> Option<&'static str> {
    Some(match operator {
        BinaryOperator::Equality => "!=",
        BinaryOperator::Inequality => "==",
        BinaryOperator::StrictEquality => "!==",
        BinaryOperator::StrictInequality => "===",
        _ => return None,
    })
}

/// Source text of the expression with the parentheses around it.
fn parenthesised_text<'a>(expression: &Expression, ctx: &LintContext<'a>) -> &'a str {
    ctx.source_range(parenthesised_span(&ctx.source_code(), expression.span()))
}

/// Source text of an expression with the opposite boolean value.
fn invert<'a>(expression: &'a Expression<'a>, ctx: &LintContext) -> String {
    if let Expression::BinaryExpression(binary) = expression
        && let Some(inverse) = inverse(binary.operator)
    {
        let source_code = ctx.source_code();
        let left_end = binary.left.without_parentheses().span().end;
        let operator = source_code.find_token_after(left_end, |token| {
            source_code.value(token) == binary.operator.as_str()
        });
        if let Some(operator) = operator {
            let span = parenthesised_span(&source_code, binary.span);
            let before = ctx.source_range(Span::new(span.start, operator.start()));
            let after = ctx.source_range(Span::new(operator.end(), span.end));
            return format!("{before}{inverse}{after}");
        }
    }
    let text = parenthesised_text(expression, ctx);
    if precedence_of(AstKind::from_expression(expression)) < UNARY_PRECEDENCE {
        format!("!({text})")
    } else {
        format!("!{text}")
    }
}

/// What replaces `test ? true : false` and the other three pairs. `None` if nothing is safe.
fn boolean_replacement<'a>(
    expression: &'a ConditionalExpression<'a>,
    consequent: bool,
    alternate: bool,
    ctx: &LintContext,
) -> Option<String> {
    let test = expression.test.without_parentheses();
    if consequent == alternate {
        // Dropping any other test could drop a side effect
        if !matches!(test, Expression::Identifier(_)) {
            return None;
        }
        let (kind, text) = if consequent { (Kind::True, "true") } else { (Kind::False, "false") };
        let source_code = ctx.source_code();
        let needs_space = source_code.token_before(expression.span.start).is_some_and(|before| {
            before.end() == expression.span.start
                && !can_tokens_be_adjacent(
                    before.kind(),
                    source_code.value(before),
                    Some(kind),
                    text,
                )
        });
        return Some(if needs_space { format!(" {text}") } else { text.to_string() });
    }
    Some(if alternate {
        invert(test, ctx)
    } else if is_boolean_expression(test) {
        parenthesised_text(test, ctx).to_string()
    } else {
        format!("!{}", invert(test, ctx))
    })
}

/// `test || alternate`, for `test ? test : alternate`.
fn default_replacement<'a>(expression: &'a ConditionalExpression<'a>, ctx: &LintContext) -> String {
    let alternate = expression.alternate.without_parentheses();
    let is_coalesce = matches!(
        alternate,
        Expression::LogicalExpression(logical) if logical.operator == LogicalOperator::Coalesce
    );
    let needs_parentheses = (precedence_of(AstKind::from_expression(alternate)) < OR_PRECEDENCE
        || is_coalesce)
        && !is_parenthesised(&ctx.source_code(), alternate.span());
    let alternate = if needs_parentheses {
        format!("({})", ctx.source_range(alternate.span()))
    } else {
        parenthesised_text(alternate, ctx).to_string()
    };
    format!("{} || {alternate}", parenthesised_text(expression.test.without_parentheses(), ctx))
}

impl Rule for NoUnneededTernary {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::ConditionalExpression(expression) = node.kind() else { return };
        let consequent = boolean_value(&expression.consequent);
        let alternate = boolean_value(&expression.alternate);
        if let (Some(consequent), Some(alternate)) = (consequent, alternate) {
            let diagnostic = OxcDiagnostic::warn(
                "Unnecessary use of boolean literals in conditional expression.",
            )
            .with_label(expression.span);
            match boolean_replacement(expression, consequent, alternate, ctx) {
                Some(text) => {
                    ctx.diagnostic_with_fix(diagnostic, |fixer| {
                        fixer.replace(expression.span, text)
                    });
                }
                None => ctx.diagnostic(diagnostic),
            }
            return;
        }
        let test = identifier_name(&expression.test);
        if !self.0.default_assignment
            && test.is_some()
            && test == identifier_name(&expression.consequent)
        {
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn(
                    "Unnecessary use of conditional expression for default assignment.",
                )
                .with_label(expression.span),
                |fixer| fixer.replace(expression.span, default_replacement(expression, ctx)),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnneededTernary>();
}
