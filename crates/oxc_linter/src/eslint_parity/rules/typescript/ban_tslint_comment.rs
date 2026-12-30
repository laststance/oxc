use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::source_code::{is_line_break, is_whitespace},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct BanTslintComment;

/// Whether a comment is `tslint:enable` or `tslint:disable`, also for one line or the next.
fn is_tslint_directive(value: &str) -> bool {
    let ends =
        |rest: &str| rest.chars().next().is_none_or(|char| char == ':' || is_whitespace(char));
    let Some(rest) = value.trim_start_matches(is_whitespace).strip_prefix("tslint:") else {
        return false;
    };
    let Some(rest) = rest.strip_prefix("enable").or_else(|| rest.strip_prefix("disable")) else {
        return false;
    };
    ends(rest)
        || ["-line", "-next-line"].iter().any(|scope| rest.strip_prefix(scope).is_some_and(ends))
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `// tslint:` comments.
    ///
    /// ### Why is this bad?
    ///
    /// TSLint is deprecated, so these comments do nothing.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// // tslint:disable
    /// someCode();
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// someCode();
    /// ```
    BanTslintComment,
    typescript,
    style,
    fix,
    version = "1.100.0",
    short_description = "Disallow `// tslint:<rule-flag>` comments.",
);

impl Rule for BanTslintComment {
    fn run_once(&self, ctx: &LintContext) {
        let text = ctx.source_text();
        // ESLint counts the `#!` line as a comment, which is no line comment
        if let Some(hashbang) = &ctx.nodes().program().hashbang {
            check(hashbang.value.as_str(), hashbang.span, false, ctx);
        }
        for comment in ctx.semantic().comments() {
            let value = comment.content_span().source_text(text);
            check(value, comment.span, comment.is_line(), ctx);
        }
    }
}

fn check(value: &str, span: Span, is_line: bool, ctx: &LintContext) {
    if !is_tslint_directive(value) {
        return;
    }
    let value = value.trim_matches(is_whitespace);
    let shown = if is_line { format!("// {value}") } else { format!("/* {value} */") };
    let diagnostic =
        OxcDiagnostic::warn(format!("tslint comment detected: \"{shown}\"")).with_label(span);
    ctx.diagnostic_with_fix(diagnostic, |fixer| {
        let text = ctx.source_text();
        // The original takes one more character on each side, unless the comment starts its line
        let before = text[..span.start as usize]
            .chars()
            .next_back()
            .filter(|&char| !is_line_break(char) && char != '\u{feff}');
        let after = text[span.end as usize..].chars().next();
        let length =
            |char: Option<char>| char.map_or(0, |char| u32::try_from(char.len_utf8()).unwrap_or(0));
        fixer.delete_range(Span::new(span.start - length(before), span.end + length(after)))
    });
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<BanTslintComment>();
}
