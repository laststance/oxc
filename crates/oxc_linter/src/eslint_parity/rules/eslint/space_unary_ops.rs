use rustc_hash::FxHashMap;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::{Kind, Token};
use oxc_span::Span;
use oxc_syntax::operator::UnaryOperator;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{SourceCode, utils::eslint_tokens::can_tokens_be_adjacent},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct SpaceUnaryOps(Box<Config>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Config {
    /// Require a space after `new`, `delete`, `typeof`, `void`, `yield` and `await`.
    words: bool,
    /// Require a space between operators such as `-`, `!` or `++` and their operand.
    nonwords: bool,
    /// Settings for single operators, which win over `words` and `nonwords`.
    overrides: FxHashMap<String, bool>,
}

impl Default for Config {
    fn default() -> Self {
        Self { words: true, nonwords: false, overrides: FxHashMap::default() }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires or disallows spaces around unary operators.
    ///
    /// ### Why is this bad?
    ///
    /// Uneven spacing around operators makes it harder to see what they apply to.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const negated = - value;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const negated = -value;
    /// ```
    SpaceUnaryOps,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce consistent spacing before or after unary operators.",
);

impl Rule for SpaceUnaryOps {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::UnaryExpression(expression) => {
                // The first `!` of `!!`. The original does not look at the outer operator
                let is_first_bang = matches!(
                    expression.argument.without_parentheses(),
                    Expression::UnaryExpression(inner) if inner.operator == UnaryOperator::LogicalNot
                );
                self.check(expression.span, true, is_first_bang, ctx);
            }
            AstKind::UpdateExpression(expression) => {
                self.check(expression.span, expression.prefix, false, ctx);
            }
            AstKind::NewExpression(expression) => self.check(expression.span, true, false, ctx),
            AstKind::YieldExpression(expression)
                if expression.argument.is_some() && !expression.delegate =>
            {
                self.check_word(expression.span, "yield", ctx);
            }
            AstKind::AwaitExpression(expression) => {
                self.check_word(expression.span, "await", ctx);
            }
            _ => {}
        }
    }
}

impl SpaceUnaryOps {
    fn check_word(&self, span: Span, word: &str, ctx: &LintContext) {
        let source_code = ctx.source_code();
        if let [first, second, ..] = source_code.tokens_in(span) {
            self.check_word_operator(span, &source_code, (first, second), word, ctx);
        }
    }

    fn check(&self, span: Span, prefix: bool, is_first_bang: bool, ctx: &LintContext) {
        let source_code = ctx.source_code();
        let tokens = source_code.tokens_in(span);
        if tokens.len() < 2 {
            return;
        }
        // A postfix operator is the last token
        let start = if prefix { 0 } else { tokens.len() - 2 };
        let (first, second) = (&tokens[start], &tokens[start + 1]);
        if prefix && matches!(first.kind(), Kind::New | Kind::Delete | Kind::Typeof | Kind::Void) {
            let word = source_code.value(first);
            self.check_word_operator(span, &source_code, (first, second), word, ctx);
            return;
        }

        let operator = source_code.value(if prefix { first } else { second });
        let wants_space = self.0.overrides.get(operator).copied().unwrap_or(self.0.nonwords);
        let has_space = second.start() > first.end();
        let gap = Span::new(first.end(), second.start());

        if wants_space {
            if has_space || (prefix && is_first_bang) {
                return;
            }
            let message = if prefix {
                format!("Unary operator '{operator}' must be followed by whitespace.")
            } else {
                format!("Space is required before unary expressions '{operator}'.")
            };
            ctx.diagnostic_with_fix(OxcDiagnostic::warn(message).with_label(span), |fixer| {
                fixer.replace(Span::empty(first.end()), " ")
            });
        } else if has_space {
            if prefix {
                let diagnostic = OxcDiagnostic::warn(format!(
                    "Unexpected space after unary operator '{operator}'."
                ))
                .with_label(span);
                if can_tokens_be_adjacent(
                    first.kind(),
                    Some(second.kind()),
                    source_code.value(second),
                ) {
                    ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.delete_range(gap));
                } else {
                    ctx.diagnostic(diagnostic);
                }
            } else {
                ctx.diagnostic_with_fix(
                    OxcDiagnostic::warn(format!(
                        "Unexpected space before unary operator '{operator}'."
                    ))
                    .with_label(span),
                    |fixer| fixer.delete_range(gap),
                );
            }
        }
    }

    /// Operators spelled as words, such as `typeof`.
    fn check_word_operator(
        &self,
        span: Span,
        source_code: &SourceCode,
        (first, second): (&Token, &Token),
        word: &str,
        ctx: &LintContext,
    ) {
        let wants_space = self.0.overrides.get(word).copied().unwrap_or(self.0.words);
        if wants_space {
            if second.start() == first.end() {
                ctx.diagnostic_with_fix(
                    OxcDiagnostic::warn(format!(
                        "Unary word operator '{word}' must be followed by whitespace."
                    ))
                    .with_label(span),
                    |fixer| fixer.replace(Span::empty(first.end()), " "),
                );
            }
        } else if second.start() > first.end()
            && can_tokens_be_adjacent(first.kind(), Some(second.kind()), source_code.value(second))
        {
            let gap = Span::new(first.end(), second.start());
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn(format!(
                    "Unexpected space after unary word operator '{word}'."
                ))
                .with_label(span),
                |fixer| fixer.delete_range(gap),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<SpaceUnaryOps>();
}
