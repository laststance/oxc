use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        Argument, BinaryExpression, CallExpression, Expression, MemberExpression, SwitchStatement,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;
use oxc_syntax::operator::BinaryOperator;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::eslint_a::{
        is_global_reference, skip_chain_to_member, static_member_name,
    },
    fixer::RuleFixer,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct UseIsnan(Config);

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Report `switch (NaN)` and `case NaN`.
    enforce_for_switch_case: bool,
    /// Report `indexOf(NaN)` and `lastIndexOf(NaN)`.
    enforce_for_index_of: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { enforce_for_switch_case: true, enforce_for_index_of: false }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires `Number.isNaN()` or `isNaN()` to check for `NaN`.
    ///
    /// ### Why is this bad?
    ///
    /// `NaN` is not equal to anything, not even to itself, so a comparison with it never does what
    /// it looks like.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// if (foo == NaN) {}
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// if (isNaN(foo)) {}
    /// ```
    UseIsnan,
    eslint,
    correctness,
    suggestion,
    config = Config,
    version = "1.100.0",
    short_description = "Require calls to `isNaN()` when checking for `NaN`.",
);

/// Whether the expression is the global `NaN` or `Number.NaN`, also at the end of a sequence.
fn is_nan<'a>(expression: &Expression<'a>, ctx: &LintContext<'a>) -> bool {
    let mut expression = expression.without_parentheses();
    if let Expression::SequenceExpression(sequence) = expression
        && let Some(last) = sequence.expressions.last()
    {
        expression = last.without_parentheses();
    }
    if let Expression::Identifier(id) = expression {
        return id.name == "NaN" && is_global_reference(ctx.scope_manager(), "NaN", id.node_id());
    }
    let Some(member) = skip_chain_to_member(expression) else { return false };
    let Expression::Identifier(object) = member.object().without_parentheses() else {
        return false;
    };
    object.name == "Number"
        && static_member_name(member).is_some_and(|name| name == "NaN")
        && is_global_reference(ctx.scope_manager(), "Number", object.node_id())
}

fn is_sequence(expression: &Expression) -> bool {
    matches!(expression.without_parentheses(), Expression::SequenceExpression(_))
}

/// Reports a comparison with `NaN`.
fn check_binary<'a>(binary: &BinaryExpression<'a>, ctx: &LintContext<'a>) {
    let operator = binary.operator;
    if !(operator.is_equality() || operator.is_compare()) {
        return;
    }
    let is_left = is_nan(&binary.left, ctx);
    if !is_left && !is_nan(&binary.right, ctx) {
        return;
    }
    let diagnostic =
        OxcDiagnostic::warn("Use the isNaN function to compare with NaN.").with_label(binary.span);
    let (nan, compared) =
        if is_left { (&binary.left, &binary.right) } else { (&binary.right, &binary.left) };
    // `Number.isNaN` cannot say what `<` asks, and a sequence has side effects to keep
    if !operator.is_equality() || is_sequence(nan) {
        ctx.diagnostic(diagnostic);
        return;
    }

    let mut value = ctx.source_range(compared.without_parentheses().span()).to_string();
    if is_sequence(compared) {
        value = format!("({value})");
    }
    let is_negated =
        matches!(operator, BinaryOperator::Inequality | BinaryOperator::StrictInequality);
    let negation = if is_negated { "!" } else { "" };
    let fixer = RuleFixer::new(FixKind::Suggestion, ctx);
    let mut suggestions = vec![
        fixer
            .replace(binary.span, format!("{negation}Number.isNaN({value})"))
            .with_message("Replace with Number.isNaN."),
    ];
    // Only the loose operators convert their operands to numbers
    if matches!(operator, BinaryOperator::Equality | BinaryOperator::Inequality) {
        suggestions.push(
            fixer
                .replace(binary.span, format!("{negation}Number.isNaN(Number({value}))"))
                .with_message("Replace with Number.isNaN and cast to a Number."),
        );
    }
    ctx.diagnostic_with_suggestions(diagnostic, suggestions);
}

/// Reports `switch (NaN)` and `case NaN`.
fn check_switch<'a>(switch: &SwitchStatement<'a>, ctx: &LintContext<'a>) {
    if is_nan(&switch.discriminant, ctx) {
        ctx.diagnostic(
            OxcDiagnostic::warn(
                "'switch(NaN)' can never match a case clause. Use Number.isNaN instead of the switch.",
            )
            .with_label(switch.span),
        );
    }
    for case in &switch.cases {
        if case.test.as_ref().is_some_and(|test| is_nan(test, ctx)) {
            ctx.diagnostic(
                OxcDiagnostic::warn(
                    "'case NaN' can never match. Use Number.isNaN before the switch.",
                )
                .with_label(case.span),
            );
        }
    }
}

/// Reports `indexOf(NaN)` and `lastIndexOf(NaN)`.
fn check_call<'a>(call: &CallExpression<'a>, ctx: &LintContext<'a>) {
    let Some(member) = skip_chain_to_member(&call.callee) else { return };
    let Some(method) = static_member_name(member) else { return };
    let replacement = match method.as_str() {
        "indexOf" => "findIndex",
        "lastIndexOf" => "findLastIndex",
        _ => return,
    };
    if call.arguments.len() > 2 {
        return;
    }
    let Some(argument) = call.arguments.first().and_then(Argument::as_expression) else { return };
    if !is_nan(argument, ctx) {
        return;
    }
    let diagnostic =
        OxcDiagnostic::warn(format!("Array prototype method '{method}' cannot find NaN."))
            .with_label(call.span);
    if is_sequence(argument) || call.arguments.len() > 1 {
        ctx.diagnostic(diagnostic);
        return;
    }

    let (property, text) = match member {
        MemberExpression::ComputedMemberExpression(member) => {
            (member.expression.without_parentheses().span(), format!("\"{replacement}\""))
        }
        MemberExpression::StaticMemberExpression(member) => {
            (member.property.span, replacement.to_string())
        }
        MemberExpression::PrivateFieldExpression(_) => return,
    };
    let fixer = RuleFixer::new(FixKind::Suggestion, ctx);
    let mut fix = fixer.new_fix_with_capacity(2);
    fix.push(fixer.replace(property, text));
    fix.push(fixer.replace(argument.without_parentheses().span(), "Number.isNaN"));
    let message = format!("Replace with Array.prototype.{replacement}.");
    ctx.diagnostic_with_suggestions(diagnostic, [fix.with_message(message)]);
}

impl Rule for UseIsnan {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::BinaryExpression(binary) => check_binary(binary, ctx),
            AstKind::SwitchStatement(switch) if self.0.enforce_for_switch_case => {
                check_switch(switch, ctx);
            }
            AstKind::CallExpression(call) if self.0.enforce_for_index_of => check_call(call, ctx),
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<UseIsnan>();
}
