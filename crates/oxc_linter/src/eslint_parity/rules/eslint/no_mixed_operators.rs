use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::estree_nodes::is_expression,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoMixedOperators(Box<NoMixedOperatorsConfig>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct NoMixedOperatorsConfig {
    /// Lists of operators that may not be mixed. `?:` stands for the ternary operator.
    groups: Vec<Vec<String>>,
    /// Allow operators of the same precedence, such as `+` and `-`.
    allow_same_precedence: bool,
}

const DEFAULT_GROUPS: [&[&str]; 5] = [
    &["+", "-", "*", "/", "%", "**"],
    &["&", "|", "^", "~", "<<", ">>", ">>>"],
    &["==", "!=", "===", "!==", ">", ">=", "<", "<="],
    &["&&", "||"],
    &["in", "instanceof"],
];

impl Default for NoMixedOperatorsConfig {
    fn default() -> Self {
        Self { groups: vec![], allow_same_precedence: true }
    }
}

/// One operator, with the text position to report.
struct Operation {
    operator: &'static str,
    span: Span,
}

impl Operation {
    /// @param `child` - The operand before the operator.
    fn new(operator: &'static str, child: Span, end: u32, ctx: &LintContext) -> Self {
        let text = if operator == "?:" { "?" } else { operator };
        let offset = ctx.find_next_token_within(child.end, end, text).unwrap_or_default();
        #[expect(clippy::cast_possible_truncation, reason = "operators are short")]
        Self { operator, span: Span::sized(child.end + offset, text.len() as u32) }
    }
}

fn precedence(operator: &str) -> u8 {
    match operator {
        "?:" => 3,
        "||" | "??" => 4,
        "&&" => 5,
        "|" => 6,
        "^" => 7,
        "&" => 8,
        "==" | "!=" | "===" | "!==" => 9,
        "<" | "<=" | ">" | ">=" | "in" | "instanceof" => 10,
        "<<" | ">>" | ">>>" => 11,
        "+" | "-" => 12,
        "**" => 15,
        _ => 13,
    }
}

/// Reads the operator of a binary, logical or conditional expression.
///
/// @returns The operator, and the operand before it if that is an expression.
fn operation<'a>(
    kind: AstKind<'a>,
    ctx: &LintContext<'a>,
) -> Option<(Operation, Option<&'a Expression<'a>>)> {
    Some(match kind {
        AstKind::BinaryExpression(it) => {
            let operator = it.operator.as_str();
            (Operation::new(operator, it.left.span(), it.span.end, ctx), Some(&it.left))
        }
        AstKind::LogicalExpression(it) => {
            let operator = it.operator.as_str();
            (Operation::new(operator, it.left.span(), it.span.end, ctx), Some(&it.left))
        }
        AstKind::ConditionalExpression(it) => {
            (Operation::new("?:", it.test.span(), it.span.end, ctx), Some(&it.test))
        }
        // ESTree has no own node for `#a in b`
        AstKind::PrivateInExpression(it) => {
            (Operation::new("in", it.left.span, it.span.end, ctx), None)
        }
        _ => return None,
    })
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires parentheses where an expression mixes different operators.
    ///
    /// ### Why is this bad?
    ///
    /// Few readers know the precedence of every operator. Parentheses show the order at once.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// var foo = a && b < 0 || c > 0 || d + 1 === 0;
    /// var bar = a + b * c;
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// var foo = (a && b < 0) || c > 0 || d + 1 === 0;
    /// var bar = a + (b * c);
    /// ```
    /// <!-- oxfmt-ignore-end -->
    NoMixedOperators,
    eslint,
    style,
    config = NoMixedOperatorsConfig,
    version = "1.100.0",
    short_description = "Disallow mixed binary operators.",
);

impl Rule for NoMixedOperators {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<NoMixedOperatorsConfig>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if !matches!(
            node.kind(),
            AstKind::BinaryExpression(_)
                | AstKind::LogicalExpression(_)
                | AstKind::PrivateInExpression(_)
        ) {
            return;
        }
        // A pair of parentheses is a node in Oxc, so it ends the search here
        let Some((outer, first)) = operation(ctx.nodes().parent_kind(node.id()), ctx) else {
            return;
        };
        let Some((inner, _)) = operation(node.kind(), ctx) else { return };
        if inner.operator == outer.operator
            || !self.is_in_one_group(inner.operator, outer.operator)
            || (self.0.allow_same_precedence
                && precedence(inner.operator) == precedence(outer.operator))
        {
            return;
        }
        let is_left = first.is_some_and(|first| is_expression(first, node.id()));
        let (left, right) = if is_left { (inner, outer) } else { (outer, inner) };
        let message = format!(
            "Unexpected mix of '{}' and '{}'. Use parentheses to clarify the intended order of operations.",
            left.operator, right.operator
        );
        ctx.diagnostic(OxcDiagnostic::warn(message.clone()).with_label(left.span));
        ctx.diagnostic(OxcDiagnostic::warn(message).with_label(right.span));
    }
}

impl NoMixedOperators {
    fn is_in_one_group(&self, a: &str, b: &str) -> bool {
        if self.0.groups.is_empty() {
            DEFAULT_GROUPS.iter().any(|group| group.contains(&a) && group.contains(&b))
        } else {
            let has = |group: &[String], operator| group.iter().any(|other| other == operator);
            self.0.groups.iter().any(|group| has(group, a) && has(group, b))
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoMixedOperators>();
}
