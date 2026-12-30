use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::nextjs::{after_pages, element_name, find_attribute, is_document},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoStyledJsxInDocument;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `<style jsx>` in `pages/_document`.
    ///
    /// ### Why is this bad?
    ///
    /// `styled-jsx` does not work in the custom document.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule, in `pages/_document.js`:
    /// ```jsx
    /// <style jsx>{`p { color: red }`}</style>
    /// ```
    ///
    /// Examples of **correct** code for this rule, in `pages/_document.js`:
    /// ```jsx
    /// <style>{`p { color: red }`}</style>
    /// ```
    NoStyledJsxInDocument,
    nextjs,
    correctness,
    version = "1.100.0",
    short_description = "Disallow `styled-jsx` in `pages/_document`.",
);

impl Rule for NoStyledJsxInDocument {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        if element_name(&element.name) != Some("style")
            || find_attribute(element, "jsx").is_none()
            || !after_pages(&ctx.file_path().to_string_lossy()).is_some_and(is_document)
        {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn(
                "`styled-jsx` should not be used in `pages/_document.js`. See: https://nextjs.org/docs/messages/no-styled-jsx-in-document",
            )
            .with_label(element.span),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoStyledJsxInDocument>();
}
