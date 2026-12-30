use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::{Kind, Token};
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::SourceCode,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct MultilineTernary(Mode);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum Mode {
    /// Put each part on its own line.
    #[default]
    Always,
    /// Like `always`, unless the whole expression fits on one line.
    AlwaysMultiline,
    /// Keep the expression free of line breaks between its parts.
    Never,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces line breaks between the parts of a ternary expression.
    ///
    /// ### Why is this bad?
    ///
    /// Mixed layouts make it harder to find the three parts.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// foo > bar ? value1 : value2;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// foo > bar ?
    ///   value1 :
    ///   value2;
    /// ```
    /// <!-- oxfmt-ignore-end -->
    MultilineTernary,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Mode,
    version = "1.100.0",
    short_description = "Enforce newlines between operands of ternary expressions.",
);

/// The tokens around a `?` or a `:`, and the report of that pair of operands.
struct Break<'c> {
    /// First token of the operand before the punctuator.
    first: &'c Token,
    /// Last token of that operand.
    before: &'c Token,
    punctuator: &'c Token,
    after: &'c Token,
}

impl Rule for MultilineTernary {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Mode>>(value).map(|mode| Self(mode.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::ConditionalExpression(expression) = node.kind() else { return };
        let source_code = ctx.source_code();
        let after = |offset: u32| {
            let mut token = source_code.token_after(offset);
            while let Some(found) = token.filter(|token| token.kind() == Kind::RParen) {
                token = source_code.token_after(found.end());
            }
            token
        };
        let (Some(question), Some(colon)) =
            (after(expression.test.span().end), after(expression.consequent.span().end))
        else {
            return;
        };
        let (
            Some(first_test),
            Some(last_test),
            Some(first_consequent),
            Some(last_consequent),
            Some(first_alternate),
        ) = (
            source_code.first_token(expression.span),
            source_code.token_before(question.start()),
            source_code.token_after(question.end()),
            source_code.token_before(colon.start()),
            source_code.token_after(colon.end()),
        )
        else {
            return;
        };
        let pairs = [
            (
                Break {
                    first: first_test,
                    before: last_test,
                    punctuator: question,
                    after: first_consequent,
                },
                "Expected newline between test and consequent of ternary expression.",
                "Unexpected newline between test and consequent of ternary expression.",
            ),
            (
                Break {
                    first: first_consequent,
                    before: last_consequent,
                    punctuator: colon,
                    after: first_alternate,
                },
                "Expected newline between consequent and alternate of ternary expression.",
                "Unexpected newline between consequent and alternate of ternary expression.",
            ),
        ];
        let has_comments = !source_code.comments_in(expression.span).is_empty();

        if self.0 == Mode::AlwaysMultiline
            && source_code.is_same_line(expression.span.start, expression.span.end)
        {
            return;
        }
        for (pair, expected, unexpected) in pairs {
            let same_line = source_code.is_same_line(pair.before.end(), pair.after.start());
            let label = Span::new(pair.first.start(), pair.before.end());
            if self.0 == Mode::Never && !same_line {
                let diagnostic = OxcDiagnostic::warn(unexpected).with_label(label);
                match joined(&pair, &source_code).filter(|_| !has_comments) {
                    Some((range, text)) => {
                        ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(range, text));
                    }
                    None => ctx.diagnostic(diagnostic),
                }
            } else if self.0 != Mode::Never && same_line {
                let diagnostic = OxcDiagnostic::warn(expected).with_label(label);
                if has_comments {
                    ctx.diagnostic(diagnostic);
                } else {
                    let gap = Span::new(pair.before.end(), pair.punctuator.start());
                    ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(gap, "\n"));
                }
            }
        }
    }
}

/// The range and text of a fix that removes the line breaks next to a `?` or a `:`.
fn joined(pair: &Break<'_>, source_code: &SourceCode<'_>) -> Option<(Span, String)> {
    let punctuator = pair.punctuator;
    let before = !source_code.is_same_line(pair.before.end(), punctuator.start());
    let after = !source_code.is_same_line(punctuator.end(), pair.after.start());
    let start = if before { pair.before.end() } else { punctuator.end() };
    let end = if after { pair.after.start() } else { punctuator.start() };
    let text = if before && after { source_code.value(punctuator) } else { "" };
    (before || after).then(|| (Span::new(start, end), text.to_string()))
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<MultilineTernary>();
}
