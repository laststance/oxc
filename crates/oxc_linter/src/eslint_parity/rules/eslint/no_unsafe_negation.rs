use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{Expression, UnaryOperator},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    AstNode,
    context::LintContext,
    fixer::RuleFixer,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoUnsafeNegation(Config);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Whether to check `<`, `>`, `<=` and `>=` too.
    enforce_for_ordering_relations: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `!` in front of the left side of `in` and `instanceof`.
    ///
    /// ### Why is this bad?
    ///
    /// `!` binds tighter, so `!key in object` asks whether `object` has a property named `true` or
    /// `false`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// if (!key in object) {
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// if (!(key in object)) {
    /// }
    /// ```
    NoUnsafeNegation,
    eslint,
    correctness,
    suggestion,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow negating the left operand of relational operators.",
);

impl Rule for NoUnsafeNegation {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::BinaryExpression(binary) = node.kind() else { return };
        // Parentheses around the negation show that it is meant
        let Expression::UnaryExpression(negation) = &binary.left else { return };
        let operator = binary.operator;
        if negation.operator != UnaryOperator::LogicalNot
            || !(operator.is_relational()
                || (self.0.enforce_for_ordering_relations && operator.is_compare()))
        {
            return;
        }
        let operator = operator.as_str();
        let fixer = RuleFixer::new(FixKind::Suggestion, ctx);
        let after_sign = Span::new(negation.span.start + 1, binary.span.end);
        let wrap = |span: Span| fixer.replace(span, format!("({})", ctx.source_range(span)));
        ctx.diagnostic_with_suggestions(
            OxcDiagnostic::warn(format!(
                "Unexpected negating the left operand of '{operator}' operator."
            ))
            .with_label(negation.span),
            [
                wrap(after_sign).with_message(format!(
                    "Negate '{operator}' expression instead of its left operand. This changes the \
                     current behavior."
                )),
                wrap(negation.span).with_message(
                    "Wrap negation in '()' to make the intention explicit. This preserves the \
                     current behavior.",
                ),
            ],
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnsafeNegation>();
}
