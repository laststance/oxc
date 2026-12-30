use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{ArrowFunctionBody, Directive, Expression, FunctionBody, FunctionType, Statement},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::{Kind, Token};
use oxc_span::Span;
use oxc_syntax::number::ToJsString;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::SourceCode,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct LinesAroundDirective(Config);

/// One setting for both sides, or one for each.
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Config {
    Both(BlankLine),
    Each { before: BlankLine, after: BlankLine },
}

impl Default for Config {
    fn default() -> Self {
        Self::Both(BlankLine::Always)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum BlankLine {
    /// Require a blank line.
    Always,
    /// Disallow a blank line.
    Never,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires or disallows blank lines around directives such as `"use strict"`.
    ///
    /// ### Why is this bad?
    ///
    /// Directives change how code runs. A blank line makes them stand out.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// "use strict";
    /// run();
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// "use strict";
    ///
    /// run();
    /// ```
    LinesAroundDirective,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Require or disallow newlines around directives.",
);

/// A statement of the directive prologue, as `astUtils.getDirectivePrologue` sees it.
struct Prologue {
    span: Span,
    /// What the message calls it.
    value: String,
}

impl Rule for LinesAroundDirective {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::Program(program) => {
                self.check(&program.directives, &program.body, true, ctx);
            }
            AstKind::Function(function)
                if matches!(
                    function.r#type,
                    FunctionType::FunctionDeclaration | FunctionType::FunctionExpression
                ) =>
            {
                if let Some(body) = &function.body {
                    self.check_body(body, ctx);
                }
            }
            AstKind::ArrowFunctionExpression(arrow) => {
                // `() => "use strict"` returns the string
                if let ArrowFunctionBody::FunctionBody(body) = &arrow.body {
                    self.check_body(body, ctx);
                }
            }
            _ => {}
        }
    }
}

impl LinesAroundDirective {
    fn check_body(&self, body: &FunctionBody, ctx: &LintContext) {
        self.check(&body.directives, &body.statements, false, ctx);
    }

    fn check(
        &self,
        directives: &[Directive],
        statements: &[Statement],
        is_program: bool,
        ctx: &LintContext,
    ) {
        let (before, after) = match self.0 {
            Config::Both(both) => (both, both),
            Config::Each { before, after } => (before, after),
        };
        // ESLint also counts a number or another literal as a directive
        let literals: Vec<Prologue> = statements
            .iter()
            .map_while(|statement| {
                let Statement::ExpressionStatement(statement) = statement else { return None };
                let value = literal_value(&statement.expression, ctx)?;
                Some(Prologue { span: statement.span, value })
            })
            .collect();
        let count = directives.len() + literals.len();
        let prologue: Vec<Prologue> = directives
            .iter()
            .map(|directive| {
                let value = &directive.expression.value;
                Prologue {
                    span: directive.span,
                    value: value
                        .as_str()
                        .map_or_else(|| directive.directive.to_string(), ToString::to_string),
                }
            })
            .chain(literals)
            .collect();
        let (Some(first), Some(last)) = (prologue.first(), prologue.last()) else { return };

        let source_code = ctx.source_code();
        let has_leading_comment =
            source_code.token_or_comment_before(first.span.start).is_some_and(|found| {
                source_code
                    .token_before(first.span.start)
                    .is_none_or(|token| found.start >= token.end())
            });
        let has_blank_before = {
            let line_before = source_code
                .token_or_comment_before(first.span.start)
                .map_or(0, |found| source_code.line_of(found.end) + 1);
            source_code.line_of(first.span.start) + 1 >= line_before + 2
        };

        if has_leading_comment {
            if before == BlankLine::Always && !has_blank_before {
                report(first, Side::Before, true, &source_code, ctx);
            }
            if before == BlankLine::Never && has_blank_before {
                report(first, Side::Before, false, &source_code, ctx);
            }
        } else if is_program && before == BlankLine::Never && has_blank_before {
            report(first, Side::Before, false, &source_code, ctx);
        }

        // Nothing follows, which is left to `padded-blocks`
        if count == directives.len() + statements.len() {
            return;
        }
        let Some(line_last) = last_token_on_line(&source_code, last.span) else { return };
        let Some(next) = source_code.token_or_comment_after(line_last.end()) else { return };
        let has_blank_after =
            source_code.line_of(next.start) >= source_code.line_of(line_last.end()) + 2;
        if after == BlankLine::Always && !has_blank_after {
            report(last, Side::After, true, &source_code, ctx);
        }
        if after == BlankLine::Never && has_blank_after {
            report(last, Side::After, false, &source_code, ctx);
        }
    }
}

/// The value of a literal as a string, if the expression is one.
fn literal_value(expression: &Expression, ctx: &LintContext) -> Option<String> {
    Some(match expression.without_parentheses() {
        Expression::StringLiteral(literal) => literal.value.as_str()?.to_string(),
        Expression::NumericLiteral(literal) => literal.value.to_js_string(),
        Expression::BooleanLiteral(literal) => literal.value.to_string(),
        Expression::NullLiteral(_) => "null".to_string(),
        Expression::BigIntLiteral(literal) => literal.value.to_string(),
        Expression::RegExpLiteral(literal) => ctx.source_range(literal.span).to_string(),
        _ => return None,
    })
}

/// The last token of the statement, not counting a `;` on a line of its own.
fn last_token_on_line<'c>(source_code: &SourceCode<'c>, span: Span) -> Option<&'c Token> {
    let last = source_code.last_token(span)?;
    match source_code.token_before(last.start()) {
        Some(previous)
            if last.kind() == Kind::Semicolon
                && !source_code.is_same_line(previous.end(), last.start()) =>
        {
            Some(previous)
        }
        _ => Some(last),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Before,
    After,
}

fn report(
    statement: &Prologue,
    side: Side,
    expected: bool,
    source_code: &SourceCode,
    ctx: &LintContext,
) {
    let location = if side == Side::Before { "before" } else { "after" };
    let value = &statement.value;
    let prefix = if expected { "Expected" } else { "Unexpected" };
    let diagnostic =
        OxcDiagnostic::warn(format!("{prefix} newline {location} \"{value}\" directive."))
            .with_label(statement.span);
    let Some(line_last) = last_token_on_line(source_code, statement.span) else { return };

    let text = source_code.text();
    // The one character next to the statement
    let range = match (side, expected) {
        (Side::Before, true) => Span::empty(statement.span.start),
        (Side::After, true) => Span::empty(line_last.end()),
        (Side::Before, false) => {
            let previous = text[..statement.span.start as usize].chars().next_back();
            let Some(previous) = previous else { return ctx.diagnostic(diagnostic) };
            #[expect(clippy::cast_possible_truncation, reason = "one char is at most 4 bytes")]
            let length = previous.len_utf8() as u32;
            Span::new(statement.span.start - length, statement.span.start)
        }
        (Side::After, false) => {
            let next = text[line_last.end() as usize..].chars().next();
            let Some(next) = next else { return ctx.diagnostic(diagnostic) };
            #[expect(clippy::cast_possible_truncation, reason = "one char is at most 4 bytes")]
            let length = next.len_utf8() as u32;
            Span::new(line_last.end(), line_last.end() + length)
        }
    };
    let replacement = if expected { "\n" } else { "" };
    ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(range, replacement));
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<LinesAroundDirective>();
}
