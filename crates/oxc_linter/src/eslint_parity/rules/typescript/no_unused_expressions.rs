use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{ChainElement, Expression},
};
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::typescript_extends_b::UnusedExpressionOptions,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoUnusedExpressions(Config);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
struct Config {
    /// Whether `a && b()` is allowed.
    allow_short_circuit: bool,
    /// Whether `a ? b() : c()` is allowed.
    allow_ternary: bool,
    /// Whether a tagged template is allowed.
    allow_tagged_templates: bool,
    /// Whether an unused JSX element is an error.
    #[serde(rename = "enforceForJSX")]
    enforce_for_jsx: bool,
    /// Whether a string statement in front of a file or a function body is allowed.
    ignore_directives: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows an expression whose value nothing uses.
    ///
    /// ### Why is this bad?
    ///
    /// The statement does nothing, so it is often a mistake.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// foo as string;
    /// a?.b;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// a?.b();
    /// import('./module');
    /// ```
    NoUnusedExpressions,
    typescript,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow unused expressions.",
);

impl Rule for NoUnusedExpressions {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::ExpressionStatement(statement) = node.kind() else { return };
        if self.is_used(&statement.expression) {
            return;
        }
        // One layer of these comes off before the core rule looks
        let expression = match statement.expression.without_parentheses() {
            Expression::TSInstantiationExpression(it) => &it.expression,
            Expression::TSAsExpression(it) => &it.expression,
            Expression::TSNonNullExpression(it) => &it.expression,
            Expression::TSTypeAssertion(it) => &it.expression,
            expression => expression,
        };
        let options = UnusedExpressionOptions {
            allow_short_circuit: self.0.allow_short_circuit,
            allow_ternary: self.0.allow_ternary,
            allow_tagged_templates: self.0.allow_tagged_templates,
            enforce_for_jsx: self.0.enforce_for_jsx,
            ignore_directives: self.0.ignore_directives,
        };
        options.check(node, statement, expression, ctx);
    }
}

impl NoUnusedExpressions {
    /// Whether the expression is an optional call or an import, also behind the allowed operators.
    fn is_used(&self, expression: &Expression) -> bool {
        match expression.without_parentheses() {
            Expression::LogicalExpression(logical) if self.0.allow_short_circuit => {
                self.is_used(&logical.right)
            }
            Expression::ConditionalExpression(conditional) if self.0.allow_ternary => {
                self.is_used(&conditional.alternate) && self.is_used(&conditional.consequent)
            }
            Expression::ChainExpression(chain) => {
                matches!(chain.expression, ChainElement::CallExpression(_))
            }
            Expression::ImportExpression(_) => true,
            _ => false,
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnusedExpressions>();
}
