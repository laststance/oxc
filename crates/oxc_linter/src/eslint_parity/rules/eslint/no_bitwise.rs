use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    AstNode,
    context::LintContext,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoBitwise(Box<NoBitwiseConfig>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct NoBitwiseConfig {
    /// Bitwise operators that are fine.
    allow: Vec<String>,
    /// Allow `x | 0`, which casts `x` to a 32 bit integer.
    int32_hint: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows the bitwise operators `&`, `|`, `^`, `~`, `<<`, `>>`, `>>>` and their assignment
    /// forms.
    ///
    /// ### Why is this bad?
    ///
    /// Bitwise operators are rare in JavaScript. `&` or `|` is often a mistyped `&&` or `||`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const x = y | z;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const x = y || z;
    /// ```
    NoBitwise,
    eslint,
    restriction,
    config = NoBitwiseConfig,
    version = "1.100.0",
    short_description = "Disallow bitwise operators.",
);

fn is_bitwise(operator: &str) -> bool {
    matches!(
        operator,
        "^" | "|" | "&" | "<<" | ">>" | ">>>" | "^=" | "|=" | "&=" | "<<=" | ">>=" | ">>>=" | "~"
    )
}

impl NoBitwise {
    fn check(&self, operator: &str, span: Span, ctx: &LintContext) {
        if is_bitwise(operator) && !self.0.allow.iter().any(|allowed| allowed == operator) {
            ctx.diagnostic(
                OxcDiagnostic::warn(format!("Unexpected use of '{operator}'.")).with_label(span),
            );
        }
    }
}

impl Rule for NoBitwise {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<NoBitwiseConfig>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::BinaryExpression(binary) => {
                let operator = binary.operator.as_str();
                // `x | 0` casts to a 32 bit integer
                if self.0.int32_hint
                    && operator == "|"
                    && matches!(
                        binary.right.without_parentheses(),
                        Expression::NumericLiteral(number) if number.value == 0.0
                    )
                {
                    return;
                }
                self.check(operator, binary.span, ctx);
            }
            AstKind::AssignmentExpression(assignment) => {
                self.check(assignment.operator.as_str(), assignment.span, ctx);
            }
            AstKind::UnaryExpression(unary) => {
                self.check(unary.operator.as_str(), unary.span, ctx);
            }
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoBitwise>();
}
