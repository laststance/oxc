use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use oxc_ast::{
    AstKind,
    ast::{BinaryOperator, Expression, UnaryOperator},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;
use oxc_type_aware::{
    checker::{Type, TypeFlags},
    core::P,
};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ts_api_utils::{is_type_flag_set, is_type_parameter},
        typescript::{
            estree_parent_node, is_conditional_test, is_strict_null_checks,
            report_no_strict_null_checks, unparenthesized,
        },
        typescript_wrapping_fixer::{is_strong_precedence_node, is_weak_precedence_parent},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoUnnecessaryBooleanLiteralCompare(Config);

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Whether code may compare a value that can be `null` or `undefined` with `false`.
    allow_comparing_nullable_booleans_to_false: bool,
    /// Whether code may compare a value that can be `null` or `undefined` with `true`.
    allow_comparing_nullable_booleans_to_true: bool,
    /// Whether to run without the compiler option `strictNullChecks`. The rule misses code then.
    allow_rule_to_run_without_strict_null_checks_i_know_what_i_am_doing: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            allow_comparing_nullable_booleans_to_false: true,
            allow_comparing_nullable_booleans_to_true: true,
            allow_rule_to_run_without_strict_null_checks_i_know_what_i_am_doing: false,
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows comparing a boolean with `true` or `false`.
    ///
    /// ### Why is this bad?
    ///
    /// The comparison gives the same boolean again, or its opposite.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// declare const isReady: boolean;
    /// if (isReady === true) {
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// declare const isReady: boolean;
    /// if (isReady) {
    /// }
    /// ```
    NoUnnecessaryBooleanLiteralCompare,
    typescript,
    suspicious,
    fix,
    types,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow unnecessary equality comparisons against boolean literals.",
);

impl Rule for NoUnnecessaryBooleanLiteralCompare {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn to_configuration(&self) -> Option<Result<serde_json::Value, serde_json::Error>> {
        Some(serde_json::to_value(&self.0))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let comparison = match node.kind() {
            AstKind::Program(_) => {
                if !self.0.allow_rule_to_run_without_strict_null_checks_i_know_what_i_am_doing
                    && !is_strict_null_checks(ctx.types())
                {
                    report_no_strict_null_checks(ctx);
                }
                return;
            }
            AstKind::BinaryExpression(it) if it.operator.is_equality() => it,
            _ => return,
        };
        let literal = |side: &Expression<'a>| match unparenthesized(side) {
            Expression::BooleanLiteral(it) => Some(it.value),
            _ => None,
        };
        let (literal, expression) = match (literal(&comparison.right), literal(&comparison.left)) {
            (Some(value), _) => (value, unparenthesized(&comparison.left)),
            (None, Some(value)) => (value, unparenthesized(&comparison.right)),
            (None, None) => return,
        };
        let types = ctx.types();
        let mut ty = types.type_of(expression);
        if is_type_parameter(ty) {
            let Some(constraint) = types.checker().get_base_constraint_of_type(ty) else { return };
            ty = constraint;
        }
        let is_nullable = if is_boolean(ty) {
            false
        } else if is_nullable_boolean(ty) {
            true
        } else {
            return;
        };
        if is_nullable
            && if literal {
                self.0.allow_comparing_nullable_booleans_to_true
            } else {
                self.0.allow_comparing_nullable_booleans_to_false
            }
        {
            return;
        }

        let is_negated = matches!(
            comparison.operator,
            BinaryOperator::Inequality | BinaryOperator::StrictInequality
        );
        let message = match (is_nullable, literal, is_negated) {
            (true, true, true) => {
                "This expression unnecessarily compares a nullable boolean value to true instead of negating it."
            }
            (true, true, false) => {
                "This expression unnecessarily compares a nullable boolean value to true instead of using it directly."
            }
            (true, false, _) => {
                "This expression unnecessarily compares a nullable boolean value to false instead of using the ?? operator to provide a default."
            }
            (false, _, true) => {
                "This expression unnecessarily compares a boolean value to a boolean instead of negating it."
            }
            (false, _, false) => {
                "This expression unnecessarily compares a boolean value to a boolean instead of using it directly."
            }
        };
        let diagnostic = OxcDiagnostic::warn(message).with_label(comparison.span);
        ctx.diagnostic_with_fix(diagnostic, |fixer| {
            // `!(a === true)` changes as a whole
            let parent = estree_parent_node(node.id(), ctx).kind();
            let is_in_negation = matches!(parent, AstKind::UnaryExpression(it)
                if it.operator == UnaryOperator::LogicalNot);
            let replaced = if is_in_negation { parent } else { node.kind() };
            let is_opposite = is_in_negation ^ is_negated ^ !literal;

            let expression = AstKind::from_expression(expression);
            let mut code = Code {
                text: ctx.source_range(expression.span()).to_string(),
                is_loose: !is_strong_precedence_node(expression),
            };
            if is_nullable && !is_opposite && !is_conditional_test(replaced.node_id(), ctx) {
                code.add_default("false");
            } else {
                // `null === false` is false, so a missing value counts as `true` here
                if is_nullable && !literal {
                    code.add_default("true");
                }
                if is_opposite {
                    code.close();
                    code.text.insert(0, '!');
                }
            }
            if is_weak_precedence_parent(replaced, ctx) {
                code.close();
            }
            fixer.replace(replaced.span(), code.text)
        });
    }
}

/// New code, and whether it needs parentheses in front of or behind an operator.
struct Code {
    text: String,
    is_loose: bool,
}

impl Code {
    fn close(&mut self) {
        if self.is_loose {
            self.text = format!("({})", self.text);
            self.is_loose = false;
        }
    }

    fn add_default(&mut self, value: &str) {
        self.close();
        self.text = format!("{} ?? {value}", self.text);
        self.is_loose = true;
    }
}

fn is_boolean(ty: P<Type>) -> bool {
    is_type_flag_set(ty, TypeFlags::Boolean | TypeFlags::BooleanLiteral)
}

/// Whether the type is a boolean, or else `null` or `undefined`.
fn is_nullable_boolean(ty: P<Type>) -> bool {
    if !ty.is_union() {
        return false;
    }
    let is_nullish =
        |part: &&P<Type>| is_type_flag_set(**part, TypeFlags::Undefined | TypeFlags::Null);
    let (nullish, others): (Vec<&P<Type>>, Vec<&P<Type>>) = ty.types().iter().partition(is_nullish);
    !nullish.is_empty() && !others.is_empty() && others.into_iter().all(|part| is_boolean(*part))
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnnecessaryBooleanLiteralCompare>();
}
