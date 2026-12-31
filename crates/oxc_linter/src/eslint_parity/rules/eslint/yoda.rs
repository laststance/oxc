use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{BinaryExpression, Expression, LogicalExpression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::{Kind, Token};
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::{BinaryOperator, LogicalOperator, UnaryOperator};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        automatic_semicolons::{is_start_of_expression_statement, needs_preceding_semicolon},
        eslint_tokens::{can_tokens_be_adjacent, is_parenthesised, is_template},
        estree_nodes::parent,
        same_reference::{Keys, Side, is_same_reference},
        static_value::{binary, static_value},
    },
    rule::{Rule, TupleRuleConfig},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct Yoda(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Config(When, Options);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum When {
    /// The literal comes first.
    Always,
    /// The literal comes last.
    #[default]
    Never,
}

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Options {
    /// Accept a literal that comes first in a range test, such as `(0 < x && x < 1)`.
    except_range: bool,
    /// Only report `==` and `===`.
    only_equality: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires or disallows conditions that put the literal first, such as `"red" === color`.
    ///
    /// ### Why is this bad?
    ///
    /// People read a condition as "color is red", not "red is color".
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule with the default `"never"` option:
    /// ```js
    /// if ("red" === color) {}
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// if (color === "red") {}
    /// ```
    Yoda,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Require or disallow \"Yoda\" conditions.",
);

/// Matches literals, negative numbers and template literals without `${}`.
fn is_literal_like(expression: &Expression) -> bool {
    match expression.without_parentheses() {
        Expression::UnaryExpression(unary) => {
            unary.operator == UnaryOperator::UnaryNegation
                && matches!(
                    unary.argument.without_parentheses(),
                    Expression::NumericLiteral(_) | Expression::BigIntLiteral(_)
                )
        }
        Expression::TemplateLiteral(literal) => literal.expressions.is_empty(),
        expression => expression.is_literal(),
    }
}

/// Whether two ends of a range test are in order. An end that is no literal is taken to be.
fn is_ordered<'a>(
    low: &'a Expression<'a>,
    high: &'a Expression<'a>,
    ctx: &LintContext<'a>,
) -> bool {
    match (is_literal_like(low), is_literal_like(high)) {
        (false, false) => false,
        (true, true) => {
            let low = static_value(low.without_parentheses(), ctx);
            let high = static_value(high.without_parentheses(), ctx);
            let (Some(low), Some(high)) = (low, high) else { return false };
            binary(BinaryOperator::LessEqualThan, &low, &high)
                .is_ok_and(|result| result.is_truthy())
        }
        _ => true,
    }
}

/// Whether both expressions surely read the same value.
fn is_same(left: &Expression, right: &Expression) -> bool {
    is_same_reference(Side::of(left), Side::of(right), Keys::ByName)
}

/// Whether the comparison is half of `(0 <= x && x < 1)` or `(x < 0 || 1 <= x)`.
fn is_in_range_test<'a>(node: &AstNode<'a>, ctx: &LintContext<'a>) -> bool {
    let around = parent(node.id(), ctx);
    let AstKind::LogicalExpression(logical) = around.kind() else { return false };
    let Some((left, right)) = range_sides(logical) else { return false };
    let is_test = match logical.operator {
        LogicalOperator::And => {
            is_same(&left.right, &right.left) && is_ordered(&left.left, &right.right, ctx)
        }
        LogicalOperator::Or => {
            is_same(&left.left, &right.right) && is_ordered(&left.right, &right.left, ctx)
        }
        LogicalOperator::Coalesce => false,
    };
    is_test && is_parenthesised(&ctx.source_code(), around.span())
}

/// Both sides of `&&` or `||`, if both are `<` or `<=`.
fn range_sides<'c, 'a>(
    logical: &'c LogicalExpression<'a>,
) -> Option<(&'c BinaryExpression<'a>, &'c BinaryExpression<'a>)> {
    let side = |expression: &'c Expression<'a>| match expression.without_parentheses() {
        Expression::BinaryExpression(binary)
            if matches!(
                binary.operator,
                BinaryOperator::LessThan | BinaryOperator::LessEqualThan
            ) =>
        {
            Some(&**binary)
        }
        _ => None,
    };
    Some((side(&logical.left)?, side(&logical.right)?))
}

/// The same operator, seen from the other side.
fn flipped(operator: BinaryOperator) -> &'static str {
    match operator {
        BinaryOperator::LessThan => ">",
        BinaryOperator::GreaterThan => "<",
        BinaryOperator::LessEqualThan => ">=",
        BinaryOperator::GreaterEqualThan => "<=",
        operator => operator.as_str(),
    }
}

/// The text of the comparison with its sides the other way round.
fn flipped_text<'a>(
    node: &AstNode<'a>,
    comparison: &BinaryExpression<'a>,
    ctx: &LintContext<'a>,
) -> Option<String> {
    let source_code = ctx.source_code();
    let span = comparison.span;
    let operator = source_code
        .tokens_in(Span::new(comparison.left.span().end, comparison.right.span().start))
        .iter()
        .find(|token| source_code.value(token) == comparison.operator.as_str())?;
    let last_left = source_code.token_before(operator.start())?;
    let first_right = source_code.token_after(operator.end())?;
    let text = |start, end| ctx.source_range(Span::new(start, end));

    let is_adjacent = |left: &Token, right: &Token| {
        can_tokens_be_adjacent(left.kind(), Some(right.kind()), source_code.value(right))
    };
    let before = source_code.token_before(span.start);
    let mut prefix = before
        .filter(|before| before.end() == span.start && !is_adjacent(before, first_right))
        .map_or("", |_| " ");
    let suffix = source_code
        .token_after(span.end)
        .filter(|after| after.start() == span.end && !is_adjacent(last_left, after))
        .map_or("", |_| " ");

    let mut swapped = format!(
        "{}{}{}{}{}",
        text(first_right.start(), span.end),
        text(last_left.end(), operator.start()),
        flipped(comparison.operator),
        text(operator.end(), first_right.start()),
        text(span.start, last_left.end()),
    );
    let is_start = is_start_of_expression_statement(node, ctx);
    let value = |token: &Token| source_code.value(token);
    let before_is = |kind| before.is_some_and(|before| before.kind() == kind);
    // `function` and `class` would start a declaration here, and `{` a block
    let starts_function_or_class = matches!(value(first_right), "function" | "class")
        || (value(first_right) == "async"
            && source_code
                .token_after(first_right.end())
                .is_some_and(|next| next.end() <= span.end && value(next) == "function"));
    let needs_parens = ((is_start || before.is_some_and(|before| value(before) == "default"))
        && starts_function_or_class)
        || ((is_start || before_is(Kind::Arrow)) && first_right.kind() == Kind::LCurly);
    if needs_parens {
        swapped = format!("({swapped})");
    }

    // The line before could go on into what starts the line now
    let can_continue = is_template(first_right.kind())
        || first_right.kind() == Kind::RegExp
        || matches!(value(first_right), "(" | "[" | "+" | "-");
    let continues_update = before.is_some_and(|before| matches!(value(before), "++" | "--"))
        && (first_right.kind() == Kind::RegExp || matches!(value(first_right), "+" | "-"));
    if prefix.is_empty()
        && is_start
        && (needs_parens || can_continue)
        && (needs_preceding_semicolon(span, ctx) || continues_update)
    {
        prefix = ";";
    }
    Some(format!("{prefix}{swapped}{suffix}"))
}

impl Rule for Yoda {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Self>>(value).map(TupleRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::BinaryExpression(comparison) = node.kind() else { return };
        let Config(when, options) = *self.0;
        let operator = comparison.operator;
        if !operator.is_equality() && !operator.is_compare() {
            return;
        }
        let is_equality =
            matches!(operator, BinaryOperator::Equality | BinaryOperator::StrictEquality);
        if options.only_equality && !is_equality {
            return;
        }
        let (literal, other, side) = match when {
            When::Always => (&comparison.left, &comparison.right, "left"),
            When::Never => (&comparison.right, &comparison.left, "right"),
        };
        if !is_literal_like(other)
            || is_literal_like(literal)
            || (options.except_range && is_in_range_test(node, ctx))
        {
            return;
        }
        let diagnostic = OxcDiagnostic::warn(format!(
            "Expected literal to be on the {side} side of {}.",
            operator.as_str()
        ))
        .with_label(comparison.span);
        let Some(text) = flipped_text(node, comparison, ctx) else {
            ctx.diagnostic(diagnostic);
            return;
        };
        ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(comparison.span, text));
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<Yoda>();
}
