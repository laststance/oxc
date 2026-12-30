use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{AstNode, context::LintContext, eslint_parity::source_code::is_whitespace, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct JsxNoCommentTextnodes;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows text that looks like a comment between JSX tags.
    ///
    /// ### Why is this bad?
    ///
    /// JSX renders it as text. A comment there needs braces.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <div>// TODO</div>
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <div>{/* TODO */}</div>
    /// ```
    JsxNoCommentTextnodes,
    eslint_react,
    suspicious,
    version = "1.100.0",
    short_description = "Disallow comments that render as text.",
);

/// Whether a line of `text` starts with `//` or `/*` after whitespace.
fn has_comment_line(text: &str) -> bool {
    text.match_indices('/').any(|(at, _)| {
        if !text[at + 1..].starts_with(['/', '*']) {
            return false;
        }
        let before = &text[..at];
        let indent = &before[before.trim_end_matches(is_whitespace).len()..];
        // Only whitespace back to a line break, or to the start of the text
        indent.len() == before.len() || indent.contains(['\n', '\r', '\u{2028}', '\u{2029}'])
    })
}

impl Rule for JsxNoCommentTextnodes {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXText(text) = node.kind() else { return };
        if has_comment_line(ctx.source_range(text.span)) {
            ctx.diagnostic(
                OxcDiagnostic::warn(
                    "Possible misused comment in text node. Comments inside children section of tag should be placed inside braces.",
                )
                .with_label(text.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxNoCommentTextnodes>();
}
