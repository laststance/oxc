use cow_utils::CowUtils;

use oxc_ast::Comment;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::source_code::{is_line_break, is_whitespace},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct PreferTsExpectError;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires `@ts-expect-error` instead of `@ts-ignore`.
    ///
    /// ### Why is this bad?
    ///
    /// `@ts-ignore` stays silent after the error is gone, `@ts-expect-error` then tells.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// // @ts-ignore
    /// const str: string = 1;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// // @ts-expect-error
    /// const str: string = 1;
    /// ```
    PreferTsExpectError,
    typescript,
    pedantic,
    fix = fix,
    version = "1.100.0",
    short_description = "Enforce using `@ts-expect-error` over `@ts-ignore`.",
);

impl Rule for PreferTsExpectError {
    fn run_once(&self, ctx: &LintContext<'_>) {
        for comment in ctx.comments() {
            check(comment, ctx);
        }
    }
}

fn check(comment: &Comment, ctx: &LintContext) {
    let value = ctx.source_range(comment.content_span());
    if !value.contains("@ts-ignore") || !is_ts_ignore(value, comment.is_line()) {
        return;
    }
    let value = value.cow_replacen("@ts-ignore", "@ts-expect-error", 1);
    let text = if comment.is_line() { format!("//{value}") } else { format!("/*{value}*/") };
    ctx.diagnostic_with_fix(
        OxcDiagnostic::warn(
            "Use \"@ts-expect-error\" to ensure an error is actually being suppressed.",
        )
        .with_label(comment.span),
        |fixer| fixer.replace(comment.span, text),
    );
}

/// Whether the last line of the comment starts with `@ts-ignore`, apart from slashes and stars.
fn is_ts_ignore(value: &str, is_line: bool) -> bool {
    let last_line =
        if is_line { value } else { value.rsplit(is_line_break).next().unwrap_or(value) };
    let rest = last_line.trim_start_matches(is_whitespace);
    let rest = if is_line {
        rest.strip_prefix('/').unwrap_or(rest)
    } else {
        rest.trim_start_matches(['/', '*'])
    };
    rest.trim_start_matches(is_whitespace).starts_with("@ts-ignore")
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferTsExpectError>();
}
