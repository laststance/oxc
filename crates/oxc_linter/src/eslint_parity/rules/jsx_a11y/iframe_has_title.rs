use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::jsx_a11y::{Attributes, NoOptions, Value, element_type},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct IframeHasTitle;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a `title` on `<iframe>`.
    ///
    /// ### Why is this bad?
    ///
    /// Screen readers read the title to say what the frame holds.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <iframe />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <iframe title="Map" />
    /// ```
    IframeHasTitle,
    jsx_a11y,
    correctness,
    config = NoOptions,
    version = "1.100.0",
    short_description = "Require `title` on `<iframe>`.",
);

impl Rule for IframeHasTitle {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        // The original also takes the empty name, which only `settings['jsx-a11y'].components` can give
        if !matches!(element_type(element, ctx).as_deref(), Some("iframe" | "")) {
            return;
        }
        if matches!(Attributes::new(&element.attributes, ctx).value("title"),
            Value::String(title) if !title.is_empty())
        {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn("<iframe> elements must have a unique title property.")
                .with_label(element.span),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<IframeHasTitle>();
}
