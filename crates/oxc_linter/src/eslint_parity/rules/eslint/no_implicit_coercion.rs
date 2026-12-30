use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        AssignmentExpression, BinaryExpression, ChainElement, Expression, TemplateLiteral,
        UnaryExpression,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::{GetSpan, Span};
use oxc_str::JSStr;
use oxc_syntax::operator::{AssignmentOperator, BinaryOperator, UnaryOperator};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        eslint_b::{is_undeclared_variable, member_property},
        eslint_blocks::{can_tokens_be_adjacent, is_parenthesised},
        estree_nodes::parent,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoImplicitCoercion(Box<NoImplicitCoercionConfig>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct NoImplicitCoercionConfig {
    /// Report short conversions to a boolean.
    boolean: bool,
    /// Report short conversions to a number.
    number: bool,
    /// Report short conversions to a string.
    string: bool,
    /// Also report `` `${x}` ``.
    disallow_template_shorthand: bool,
    /// Operators that are fine.
    allow: Vec<Allow>,
}

impl Default for NoImplicitCoercionConfig {
    fn default() -> Self {
        Self {
            boolean: true,
            number: true,
            string: true,
            disallow_template_shorthand: false,
            allow: vec![],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
enum Allow {
    #[serde(rename = "~")]
    Tilde,
    #[serde(rename = "!!")]
    DoubleNot,
    #[serde(rename = "+")]
    Plus,
    #[serde(rename = "- -")]
    DoubleMinus,
    #[serde(rename = "-")]
    Minus,
    #[serde(rename = "*")]
    Multiply,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows short forms that convert a value, such as `!!x`, `+x` and `"" + x`.
    ///
    /// ### Why is this bad?
    ///
    /// `Boolean(x)`, `Number(x)` and `String(x)` say what they do.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const b = !!foo;
    /// const n = +foo;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const b = Boolean(foo);
    /// const n = Number(foo);
    /// ```
    NoImplicitCoercion,
    eslint,
    style,
    tokens,
    fix_suggestion,
    config = NoImplicitCoercionConfig,
    version = "1.100.0",
    short_description = "Disallow shorthand type conversions.",
);

/// What the rule may do to the code.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Offer {
    Fix,
    Suggestion,
    Nothing,
}

/// Reports `span` and offers `recommendation` in its place.
///
/// @param first - Kind and text of the first token of the recommendation.
fn report(span: Span, recommendation: &str, first: (Kind, &str), offer: Offer, ctx: &LintContext) {
    let diagnostic = OxcDiagnostic::warn(format!(
        "Unexpected implicit coercion encountered. Use `{recommendation}` instead."
    ))
    .with_label(span);
    if offer == Offer::Nothing {
        ctx.diagnostic(diagnostic);
        return;
    }
    let source_code = ctx.source_code();
    // A space, if the new text would join the token before
    let joins = source_code.token_before(span.start).is_some_and(|before| {
        before.end() == span.start
            && !can_tokens_be_adjacent(
                before.kind(),
                source_code.value(before),
                Some(first.0),
                first.1,
            )
    });
    let text = if joins { format!(" {recommendation}") } else { recommendation.to_string() };
    if offer == Offer::Fix {
        ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(span, text));
    } else {
        ctx.diagnostic_with_suggestion(diagnostic, |fixer| {
            fixer.replace(span, text).with_message(format!("Use `{recommendation}` instead."))
        });
    }
}

/// Reports with `Name(operand)` as the recommendation.
fn report_call(span: Span, name: &str, operand: &Expression, offer: Offer, ctx: &LintContext) {
    let operand = operand.without_parentheses();
    let text = ctx.source_range(operand.span());
    // Without parentheses the commas of a sequence would separate arguments
    let recommendation = if matches!(operand, Expression::SequenceExpression(_)) {
        format!("{name}(({text}))")
    } else {
        format!("{name}({text})")
    };
    report(span, &recommendation, (Kind::Ident, name), offer, ctx);
}

#[expect(clippy::float_cmp, reason = "this is JavaScript `===`")]
fn is_number(expression: &Expression, value: f64) -> bool {
    matches!(
        expression.without_parentheses(),
        Expression::NumericLiteral(number) if number.value == value
    )
}

/// A number literal, or a call of `Number`, `parseInt` or `parseFloat`.
fn is_numeric(expression: &Expression) -> bool {
    match expression.without_parentheses() {
        Expression::NumericLiteral(_) => true,
        Expression::CallExpression(call) => matches!(
            call.callee.without_parentheses(),
            Expression::Identifier(id)
                if matches!(id.name.as_str(), "Number" | "parseInt" | "parseFloat")
        ),
        _ => false,
    }
}

fn is_string_literal(expression: &Expression) -> bool {
    matches!(
        expression.without_parentheses(),
        Expression::StringLiteral(_) | Expression::TemplateLiteral(_)
    )
}

/// A string literal, or a call of `String`.
fn is_string_type(expression: &Expression) -> bool {
    is_string_literal(expression)
        || matches!(
            expression.without_parentheses(),
            Expression::CallExpression(call)
                if matches!(
                    call.callee.without_parentheses(),
                    Expression::Identifier(id) if id.name == "String"
                )
        )
}

fn is_empty_string(expression: &Expression) -> bool {
    match expression.without_parentheses() {
        Expression::StringLiteral(literal) => literal.value.is_empty(),
        Expression::TemplateLiteral(template) => {
            template.quasis.len() == 1
                && template.quasis[0].value.cooked.is_some_and(JSStr::is_empty)
        }
        _ => false,
    }
}

/// Whether the expression is `indexOf()` or `lastIndexOf()`, also through a chain.
fn is_index_of_call(expression: &Expression, ctx: &LintContext) -> bool {
    let call = match expression.without_parentheses() {
        Expression::CallExpression(call) => call,
        Expression::ChainExpression(chain) => match &chain.expression {
            ChainElement::CallExpression(call) => call,
            _ => return false,
        },
        _ => return false,
    };
    let callee = ctx.nodes().get_node(call.callee.without_parentheses().node_id());
    member_property(callee, ctx).is_some_and(|(name, _)| name == "indexOf" || name == "lastIndexOf")
}

impl NoImplicitCoercion {
    fn allows(&self, operator: Allow) -> bool {
        self.0.allow.contains(&operator)
    }

    fn check_unary<'a>(
        &self,
        node: &AstNode<'a>,
        unary: &UnaryExpression<'a>,
        ctx: &LintContext<'a>,
    ) {
        let argument = unary.argument.without_parentheses();
        let inner = match argument {
            Expression::UnaryExpression(inner) => Some(inner),
            _ => None,
        };
        match unary.operator {
            // `!!foo`
            UnaryOperator::LogicalNot if self.0.boolean && !self.allows(Allow::DoubleNot) => {
                let Some(inner) = inner.filter(|inner| inner.operator == UnaryOperator::LogicalNot)
                else {
                    return;
                };
                let scopes = ctx.scope_manager();
                let scope = scopes.scope_of(node.id(), ctx);
                let offer = if is_undeclared_variable(ctx, scopes, scope, "Boolean") {
                    Offer::Fix
                } else {
                    Offer::Suggestion
                };
                report_call(unary.span, "Boolean", &inner.argument, offer, ctx);
            }
            // `~foo.indexOf(bar)`
            UnaryOperator::BitwiseNot if self.0.boolean && !self.allows(Allow::Tilde) => {
                if !is_index_of_call(argument, ctx) {
                    return;
                }
                // A chain gives `undefined` when nothing is there, and that is not a match
                let comparison = if matches!(argument, Expression::ChainExpression(_)) {
                    ">= 0"
                } else {
                    "!== -1"
                };
                let text = ctx.source_range(argument.span());
                let recommendation = format!("{text} {comparison}");
                report(unary.span, &recommendation, (Kind::Ident, ""), Offer::Nothing, ctx);
            }
            // `+foo`
            UnaryOperator::UnaryPlus
                if self.0.number && !self.allows(Allow::Plus) && !is_numeric(argument) =>
            {
                report_call(unary.span, "Number", argument, Offer::Suggestion, ctx);
            }
            // `-(-foo)`
            UnaryOperator::UnaryNegation if self.0.number && !self.allows(Allow::DoubleMinus) => {
                if let Some(inner) =
                    inner.filter(|inner| inner.operator == UnaryOperator::UnaryNegation)
                    && !is_numeric(&inner.argument)
                {
                    report_call(unary.span, "Number", &inner.argument, Offer::Suggestion, ctx);
                }
            }
            _ => {}
        }
    }

    fn check_binary<'a>(
        &self,
        node: &AstNode<'a>,
        binary: &BinaryExpression<'a>,
        ctx: &LintContext<'a>,
    ) {
        let BinaryExpression { left, right, operator, span, .. } = binary;
        match operator {
            // `1 * foo`
            BinaryOperator::Multiplication
                if self.0.number
                    && !self.allows(Allow::Multiply)
                    && (is_number(left, 1.0) || is_number(right, 1.0)) =>
            {
                // `a * 1 / b` reads as `a * (1 / b)`
                let is_fraction = is_number(right, 1.0)
                    && matches!(
                        parent(node.id(), ctx).kind(),
                        AstKind::BinaryExpression(around)
                            if around.operator == BinaryOperator::Division
                                && around.left.without_parentheses().span() == *span
                    )
                    && !is_parenthesised(&ctx.source_code(), *span);
                if is_fraction {
                    return;
                }
                // The first side that is neither a calculation nor already a number
                let is_other = |side: &&Expression| {
                    let side = side.without_parentheses();
                    !matches!(
                        side,
                        Expression::BinaryExpression(_) | Expression::PrivateInExpression(_)
                    ) && !is_numeric(side)
                };
                if let Some(operand) = [right, left].into_iter().find(is_other) {
                    report_call(*span, "Number", operand, Offer::Suggestion, ctx);
                }
            }
            // `foo - 0`
            BinaryOperator::Subtraction
                if self.0.number
                    && !self.allows(Allow::Minus)
                    && is_number(right, 0.0)
                    && !is_numeric(left) =>
            {
                report_call(*span, "Number", left, Offer::Suggestion, ctx);
            }
            // `"" + foo`
            BinaryOperator::Addition
                if self.0.string
                    && !self.allows(Allow::Plus)
                    && ((is_empty_string(left) && !is_string_type(right))
                        || (is_empty_string(right) && !is_string_type(left))) =>
            {
                let operand = if is_empty_string(left) { right } else { left };
                report_call(*span, "String", operand, Offer::Suggestion, ctx);
            }
            _ => {}
        }
    }

    /// `foo += ""`.
    fn check_assignment(&self, assignment: &AssignmentExpression, ctx: &LintContext) {
        if assignment.operator != AssignmentOperator::Addition
            || !self.0.string
            || self.allows(Allow::Plus)
            || !is_empty_string(&assignment.right)
        {
            return;
        }
        let target = assignment.left.span();
        let code = ctx.source_range(target);
        let source_code = ctx.source_code();
        let Some(first) = source_code.first_token(target) else { return };
        report(
            assignment.span,
            &format!("{code} = String({code})"),
            (first.kind(), source_code.value(first)),
            Offer::Suggestion,
            ctx,
        );
    }

    /// `` `${foo}` ``.
    fn check_template(&self, node: &AstNode, template: &TemplateLiteral, ctx: &LintContext) {
        let [expression] = template.expressions.as_slice() else { return };
        if !self.0.disallow_template_shorthand
            || matches!(parent(node.id(), ctx).kind(), AstKind::TaggedTemplateExpression(_))
            || template.quasis.iter().any(|quasi| !quasi.value.cooked.is_some_and(JSStr::is_empty))
            || is_string_type(expression)
        {
            return;
        }
        report_call(template.span, "String", expression, Offer::Suggestion, ctx);
    }
}

impl Rule for NoImplicitCoercion {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<NoImplicitCoercionConfig>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext) {
        // The original reports a binary expression when it leaves it, so inner ones come first. Two
        // reports can start at the same place, and then their order shows.
        for node in ctx.nodes().into_iter().rev() {
            match node.kind() {
                AstKind::UnaryExpression(unary) => self.check_unary(node, unary, ctx),
                AstKind::BinaryExpression(binary) => self.check_binary(node, binary, ctx),
                AstKind::AssignmentExpression(assignment) => {
                    self.check_assignment(assignment, ctx);
                }
                AstKind::TemplateLiteral(template) => self.check_template(node, template, ctx),
                _ => {}
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoImplicitCoercion>();
}
