use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{
        source_code::{is_line_break, is_whitespace},
        utils::estree_nodes::parent,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct JsxNoCommentTextnodes;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows text between tags that looks like a comment.
    ///
    /// ### Why is this bad?
    ///
    /// JSX has no comments there, so the page shows the text with its `//` or `/*`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// const element = <div>// empty div</div>;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// const element = <div>{/* empty div */}</div>;
    /// ```
    JsxNoCommentTextnodes,
    react,
    suspicious,
    version = "1.100.0",
    short_description = "Disallow comments from being inserted as text nodes.",
);

/// Whether a line of the text starts with `//` or `/*`.
fn has_comment(text: &str) -> bool {
    text.match_indices(['/']).any(|(at, _)| {
        let before = text[..at].trim_end_matches(is_whitespace);
        text[at + 1..].starts_with(['/', '*'])
            && (before.is_empty() || text[before.len()..at].contains(is_line_break))
    })
}

impl Rule for JsxNoCommentTextnodes {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let span = match node.kind() {
            AstKind::JSXText(text) => text.span,
            AstKind::StringLiteral(literal) => literal.span,
            _ => return,
        };
        // The original also looks at strings. `{..."a"}` is the only place that it does not leave out.
        let is_checked = matches!(node.kind(), AstKind::JSXText(_))
            || matches!(
                parent(node.id(), ctx).kind(),
                AstKind::JSXSpreadAttribute(_) | AstKind::JSXSpreadChild(_)
            );
        if is_checked && has_comment(ctx.source_range(span)) {
            ctx.diagnostic(
                OxcDiagnostic::warn(
                    "Comments inside children section of tag should be placed inside braces",
                )
                .with_label(span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxNoCommentTextnodes>();
}
