use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};
use oxc_str::JSStr;
use oxc_syntax::operator::UnaryOperator;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{eslint_a::is_global_reference, estree_nodes::parent},
    fixer::RuleFixer,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct ValidTypeof(Config);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Only accept a string, or another `typeof`, on the other side.
    require_string_literals: bool,
}

const VALID_TYPES: [&str; 8] =
    ["symbol", "undefined", "object", "boolean", "number", "string", "function", "bigint"];

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires `typeof` to be compared with a type name that it can give.
    ///
    /// ### Why is this bad?
    ///
    /// A comparison with a misspelled type name is never true, so the branch is dead.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// typeof foo === "strnig";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// typeof foo === "string";
    /// ```
    ValidTypeof,
    eslint,
    correctness,
    suggestion,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce comparing `typeof` expressions against valid strings.",
);

fn invalid_value(span: Span) -> OxcDiagnostic {
    OxcDiagnostic::warn("Invalid typeof comparison value.").with_label(span)
}

fn not_string(span: Span) -> OxcDiagnostic {
    OxcDiagnostic::warn("Typeof comparisons should be to string literals.").with_label(span)
}

impl Rule for ValidTypeof {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::UnaryExpression(unary) = node.kind() else { return };
        if unary.operator != UnaryOperator::Typeof {
            return;
        }
        let AstKind::BinaryExpression(binary) = parent(node.id(), ctx).kind() else { return };
        if !binary.operator.is_equality() {
            return;
        }
        let is_left = binary.left.without_parentheses().span() == unary.span;
        let sibling = if is_left { &binary.right } else { &binary.left };
        let sibling = sibling.without_parentheses();
        let span = sibling.span();

        let is_valid =
            |value: Option<&str>| value.is_some_and(|value| VALID_TYPES.contains(&value));
        match sibling {
            Expression::StringLiteral(literal) => {
                if !is_valid(literal.value.as_str()) {
                    ctx.diagnostic(invalid_value(span));
                }
            }
            Expression::TemplateLiteral(literal) if literal.expressions.is_empty() => {
                if !is_valid(literal.single_quasi().and_then(JSStr::as_str)) {
                    ctx.diagnostic(invalid_value(span));
                }
            }
            // No other literal is a string
            literal if literal.is_literal() => ctx.diagnostic(invalid_value(span)),
            Expression::Identifier(id)
                if id.name == "undefined"
                    && is_global_reference(ctx.scope_manager(), "undefined", id.node_id()) =>
            {
                let diagnostic = if self.0.require_string_literals {
                    not_string(span)
                } else {
                    invalid_value(span)
                };
                let fix = RuleFixer::new(FixKind::Suggestion, ctx)
                    .replace(span, "\"undefined\"")
                    .with_message("Use `\"undefined\"` instead of `undefined`.");
                ctx.diagnostic_with_suggestions(diagnostic, [fix]);
            }
            Expression::UnaryExpression(other) if other.operator == UnaryOperator::Typeof => {}
            _ if self.0.require_string_literals => ctx.diagnostic(not_string(span)),
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ValidTypeof>();
}
