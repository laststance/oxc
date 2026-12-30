use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::source_code::{is_line_break, is_whitespace},
    rule::{Rule, TupleRuleConfig},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct FuncCallSpacing(Config);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default)]
struct Config(Mode, Options);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Mode {
    /// Disallow space between a function and its `(`.
    #[default]
    Never,
    /// Require space between them.
    Always,
}

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Options {
    /// With `always`, the space may be a line break.
    allow_newlines: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces spacing between a function and the `(` that calls it.
    ///
    /// ### Why is this bad?
    ///
    /// A space there makes a call look like two separate expressions.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// fn ();
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// fn();
    /// ```
    FuncCallSpacing,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Require or disallow spacing between function identifiers and their invocations.",
);

impl Rule for FuncCallSpacing {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let (span, callee, optional) = match node.kind() {
            AstKind::CallExpression(call) => {
                (call.span, Some(call.callee.without_parentheses().span()), call.optional)
            }
            AstKind::NewExpression(new) => {
                (new.span, Some(new.callee.without_parentheses().span()), false)
            }
            AstKind::ImportExpression(import) => (import.span, None, false),
            _ => return,
        };
        let source_code = ctx.source_code();
        let (left, right) = if let Some(callee) = callee {
            // Parentheses of a `new` without arguments are optional
            let paren = source_code
                .token_after_of(callee.end, Kind::LParen)
                .filter(|paren| paren.end() < span.end);
            let Some(right) = paren else { return };
            let mut left = source_code.token_before(right.start());
            if left.is_some_and(|token| token.kind() == Kind::QuestionDot) {
                left = left.and_then(|token| source_code.token_before(token.start()));
            }
            (left, right)
        } else {
            let tokens = source_code.tokens_in(span);
            let Some(right) = tokens.get(1) else { return };
            (tokens.first(), right)
        };
        let Some(left) = left else { return };
        let gap = Span::new(left.end(), right.start());
        let between = source_code.text_of(gap);
        let without_comments = remove_block_comments(between);
        let has_whitespace = without_comments.contains(is_whitespace);
        let has_newline = has_whitespace && without_comments.contains(is_line_break);
        let Config(mode, options) = self.0;

        if mode == Mode::Never && has_whitespace {
            // The original ends the report one column before the `(`
            let previous = source_code.text()[..right.start() as usize].chars().next_back();
            #[expect(clippy::cast_possible_truncation, reason = "a char is at most 4 bytes")]
            let end = right.start() - previous.map_or(0, |char| char.len_utf8() as u32);
            let diagnostic =
                OxcDiagnostic::warn("Unexpected whitespace between function name and paren.")
                    .with_label(Span::new(left.end(), end));
            if source_code.comments_exist_between(left.end(), right.start()) {
                ctx.diagnostic(diagnostic);
            } else if optional {
                ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(gap, "?."));
            } else if has_newline {
                // Joining the lines can change what the code means
                ctx.diagnostic(diagnostic);
            } else {
                ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.delete_range(gap));
            }
        } else if mode == Mode::Always && !has_whitespace {
            // The original starts the report one column before the end of the callee
            let last = source_code.text()[..left.end() as usize].chars().next_back();
            #[expect(clippy::cast_possible_truncation, reason = "a char is at most 4 bytes")]
            let start = left.end() - last.map_or(0, |char| char.len_utf8() as u32);
            let diagnostic =
                OxcDiagnostic::warn("Missing space between function name and paren.")
                    .with_label(Span::new(start, right.start()));
            if optional {
                ctx.diagnostic(diagnostic);
            } else {
                ctx.diagnostic_with_fix(diagnostic, |fixer| {
                    fixer.insert_text_before_range(right.span(), " ")
                });
            }
        } else if mode == Mode::Always && !options.allow_newlines && has_newline {
            let diagnostic =
                OxcDiagnostic::warn("Unexpected newline between function name and paren.")
                    .with_label(gap);
            // Only `?.` makes it safe to join the lines
            if !optional || source_code.comments_exist_between(left.end(), right.start()) {
                ctx.diagnostic(diagnostic);
                return;
            }
            let Some(question_dot) = source_code.token_after(left.end()) else { return };
            let text = if question_dot.start() == left.end() {
                "?. "
            } else if question_dot.end() == right.start() {
                " ?."
            } else {
                " ?. "
            };
            ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(gap, text));
        }
    }
}

/// Removes `/* */` comments that open and close on one line, like the original's regex.
fn remove_block_comments(text: &str) -> String {
    let mut kept = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("/*") {
        let body = &rest[start + 2..];
        match body.find("*/") {
            Some(end) if !body[..end].contains(is_line_break) => {
                kept.push_str(&rest[..start]);
                rest = &body[end + 2..];
            }
            _ => {
                kept.push_str(&rest[..start + 1]);
                rest = &rest[start + 1..];
            }
        }
    }
    kept.push_str(rest);
    kept
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<FuncCallSpacing>();
}
