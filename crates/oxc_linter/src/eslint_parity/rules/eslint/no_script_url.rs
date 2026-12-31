use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes::parent,
        js_text::{js_text, literal_value},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoScriptUrl;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `javascript:` URLs.
    ///
    /// ### Why is this bad?
    ///
    /// The browser runs the rest of such a URL as code, which has the problems of `eval`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// location.href = "javascript:void(0)";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// location.href = "https://example.com";
    /// ```
    NoScriptUrl,
    eslint,
    style,
    version = "1.100.0",
    short_description = "Disallow `javascript:` URLs.",
);

/// Whether the text starts with `javascript:`, in any case.
fn is_script_url(text: &str) -> bool {
    text.as_bytes().get(..11).is_some_and(|start| start.eq_ignore_ascii_case(b"javascript:"))
}

fn report(span: Span, ctx: &LintContext) {
    ctx.diagnostic(OxcDiagnostic::warn("Script URL is a form of eval.").with_label(span));
}

impl Rule for NoScriptUrl {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::StringLiteral(literal) => {
                if is_script_url(&literal_value(literal, ctx)) {
                    report(literal.span, ctx);
                }
            }
            AstKind::TemplateLiteral(literal) => {
                // Only a template without `${}` has a known text
                if literal.single_quasi().is_some_and(|text| is_script_url(&js_text(text)))
                    && !matches!(
                        parent(node.id(), ctx).kind(),
                        AstKind::TaggedTemplateExpression(_)
                    )
                {
                    report(literal.span, ctx);
                }
            }
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoScriptUrl>();
}
