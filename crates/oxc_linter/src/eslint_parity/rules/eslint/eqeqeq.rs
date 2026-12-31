use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{BinaryExpression, Expression, MemberExpression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::{BinaryOperator, LogicalOperator, UnaryOperator};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        automatic_semicolons::{is_start_of_expression_statement, needs_preceding_semicolon},
        eslint_tokens::is_parenthesised,
        estree_nodes::parent,
    },
    fixer::{RuleFix, RuleFixer},
    rule::{Rule, TupleRuleConfig},
};

#[derive(Debug, Default, Clone)]
pub struct Eqeqeq(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
struct Config(Option<Mode>, Option<Options>);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum Mode {
    /// Every comparison has to be strict.
    #[default]
    Always,
    /// Allows `==` for `typeof`, two literals of one type, and `null`.
    Smart,
    /// Allows `==` for `null`.
    AllowNull,
}

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct Options {
    /// What to do with comparisons to `null`, only with `"always"`.
    null: Option<NullMode>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum NullMode {
    /// Compare with `===` and `!==`.
    #[default]
    Always,
    /// Compare with `==` and `!=`.
    Never,
    /// Either way is fine.
    Ignore,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires `===` and `!==` instead of `==` and `!=`.
    ///
    /// ### Why is this bad?
    ///
    /// `==` converts the types of its operands first, so `[] == false` and `3 == "03"` are true.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// if (x == 42) {}
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// if (x === 42) {}
    /// ```
    Eqeqeq,
    eslint,
    pedantic,
    tokens,
    fix = fix_suggestion,
    config = Config,
    version = "1.100.0",
    short_description = "Require the use of `===` and `!==`.",
);

/// What `typeof` gives for a literal, or `None` for other expressions.
fn literal_type(expression: &Expression) -> Option<&'static str> {
    Some(match expression.without_parentheses() {
        Expression::StringLiteral(_) => "string",
        Expression::TemplateLiteral(literal) if literal.expressions.is_empty() => "string",
        Expression::NumericLiteral(_) => "number",
        Expression::BooleanLiteral(_) => "boolean",
        Expression::BigIntLiteral(_) => "bigint",
        Expression::NullLiteral(_) | Expression::RegExpLiteral(_) => "object",
        _ => return None,
    })
}

/// Whether the side is `typeof x`, which always gives a string.
fn is_typeof(expression: &Expression) -> bool {
    matches!(
        expression.without_parentheses(),
        Expression::UnaryExpression(unary) if unary.operator == UnaryOperator::Typeof
    )
}

/// Whether the side is the `null` literal.
fn is_null(expression: &Expression) -> bool {
    matches!(expression.without_parentheses(), Expression::NullLiteral(_))
}

/// Whether the expression can be written twice without doing anything twice.
fn is_simple_reference(expression: &Expression) -> bool {
    let member = match expression.without_parentheses() {
        Expression::Identifier(_)
        | Expression::ImportMeta(_)
        | Expression::NewTarget(_)
        | Expression::Super(_)
        | Expression::ThisExpression(_) => return true,
        Expression::ChainExpression(chain) => chain.expression.as_member_expression(),
        expression => expression.as_member_expression(),
    };
    member.is_some_and(|member| {
        is_simple_reference(member.object())
            && match member {
                MemberExpression::ComputedMemberExpression(member) => {
                    member.expression.without_parentheses().is_literal()
                        || is_simple_reference(&member.expression)
                }
                _ => true,
            }
    })
}

/// Rewrites `a == null` to compare with `null` and `undefined`, if that reads `a` without effects.
fn add_undefined_comparison<'a>(
    node: &AstNode<'a>,
    binary: &BinaryExpression<'a>,
    operator: Span,
    expected: &str,
    fixer: RuleFixer<'_, 'a>,
    ctx: &LintContext<'a>,
) -> Option<RuleFix> {
    let is_null_on_right = is_null(&binary.right);
    let logical = match binary.operator {
        BinaryOperator::Equality => LogicalOperator::Or,
        BinaryOperator::Inequality => LogicalOperator::And,
        _ => return None,
    };
    if !is_null_on_right && !is_null(&binary.left) {
        return None;
    }
    let operand = if is_null_on_right { &binary.left } else { &binary.right };
    if !is_simple_reference(operand) {
        return None;
    }
    let scopes = ctx.scope_manager();
    // A variable of the same name would compare with something else
    let is_undefined_global =
        match scopes.variable_by_name(scopes.scope_of(node.id(), ctx), "undefined") {
            Some(variable) => scopes.variables[variable].defs.is_empty(),
            // A global is only a variable here if the file mentions it
            None => scopes.has_undeclared_global("undefined", ctx),
        };
    if !is_undefined_global {
        return None;
    }
    let operand = ctx.source_range(operand.without_parentheses().span());
    let comparison = if is_null_on_right {
        format!("{operand} {expected} undefined")
    } else {
        format!("undefined {expected} {operand}")
    };
    let needs_parentheses = !is_parenthesised(&ctx.source_code(), binary.span)
        && match parent(node.id(), ctx).kind() {
            AstKind::BinaryExpression(_) | AstKind::PrivateInExpression(_) => true,
            AstKind::LogicalExpression(around) => around.operator != logical,
            _ => false,
        };

    let fixer = fixer.for_multifix();
    let mut fix = fixer.new_fix_with_capacity(3);
    if needs_parentheses {
        let is_hazard = is_start_of_expression_statement(node, ctx)
            && needs_preceding_semicolon(binary.span, ctx);
        let open = if is_hazard { ";(" } else { "(" };
        fix.push(fixer.insert_text_before_range(binary.span, open));
    }
    fix.push(fixer.replace(operator, expected.to_string()));
    let close = if needs_parentheses { ")" } else { "" };
    fix.push(fixer.insert_text_after_range(
        binary.span,
        format!(" {} {comparison}{close}", logical.as_str()),
    ));
    Some(fix.with_message(format!("Use '{expected}' to compare with both null and undefined.")))
}

impl Rule for Eqeqeq {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::BinaryExpression(binary) = node.kind() else { return };
        let Config(mode, options) = *self.0;
        let mode = mode.unwrap_or_default();
        let null_mode = match mode {
            Mode::Always => options.and_then(|options| options.null).unwrap_or_default(),
            _ => NullMode::Ignore,
        };
        let is_null_check = is_null(&binary.right) || is_null(&binary.left);
        let operator = binary.operator.as_str();
        let expected = match binary.operator {
            BinaryOperator::Equality => "===",
            BinaryOperator::Inequality => "!==",
            BinaryOperator::StrictEquality if null_mode == NullMode::Never && is_null_check => "==",
            BinaryOperator::StrictInequality if null_mode == NullMode::Never && is_null_check => {
                "!="
            }
            _ => return,
        };
        if matches!(binary.operator, BinaryOperator::Equality | BinaryOperator::Inequality) {
            let left = literal_type(&binary.left);
            let is_allowed_by_smart = mode == Mode::Smart
                && (is_typeof(&binary.left)
                    || is_typeof(&binary.right)
                    || (left.is_some() && left == literal_type(&binary.right))
                    || is_null_check);
            if is_allowed_by_smart || (null_mode != NullMode::Always && is_null_check) {
                return;
            }
        }
        report(node, binary, operator, expected, ctx);
    }
}

/// Reports the operator. The fix is safe only if both sides surely have the same type.
fn report<'a>(
    node: &AstNode<'a>,
    binary: &BinaryExpression<'a>,
    operator: &str,
    expected: &'static str,
    ctx: &LintContext<'a>,
) {
    let (left, right) = (binary.left.span().end, binary.right.span().start);
    let source_code = ctx.source_code();
    let Some(token) = source_code
        .tokens_in(Span::new(left, right))
        .iter()
        .find(|token| source_code.value(token) == operator)
    else {
        return;
    };
    let span = token.span();
    let diagnostic =
        OxcDiagnostic::warn(format!("Expected '{expected}' and instead saw '{operator}'."))
            .with_label(span);
    let is_string = |side: &Expression| is_typeof(side) || literal_type(side) == Some("string");
    let left_type = literal_type(&binary.left);
    if (is_string(&binary.left) && is_string(&binary.right))
        || (left_type.is_some() && left_type == literal_type(&binary.right))
    {
        ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(span, expected));
        return;
    }
    let fixer = RuleFixer::new(FixKind::Suggestion, ctx);
    let replace = fixer
        .replace(span, expected)
        .with_message(format!("Use '{expected}' instead of '{operator}'."));
    let compare_both = add_undefined_comparison(node, binary, span, expected, fixer, ctx);
    ctx.diagnostic_with_suggestions(diagnostic, std::iter::once(replace).chain(compare_both));
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<Eqeqeq>();
}
