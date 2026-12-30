use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode, context::LintContext, eslint_parity::utils::nextjs::element_name, rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoHeadElement;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows the `<head>` element outside of the `app` folder.
    ///
    /// ### Why is this bad?
    ///
    /// In the `pages` folder, `<Head />` of `next/head` merges the tags of every page.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <head><title>My page</title></head>
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <Head><title>My page</title></Head>
    /// ```
    NoHeadElement,
    nextjs,
    correctness,
    version = "1.100.0",
    short_description = "Disallow the `<head>` element.",
);

impl Rule for NoHeadElement {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        // Any folder whose name ends in `app` counts, as in the original
        if element_name(&element.name) != Some("head")
            || ctx.file_path().to_string_lossy().contains("app/")
        {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn(
                "Do not use `<head>` element. Use `<Head />` from `next/head` instead. See: https://nextjs.org/docs/messages/no-head-element",
            )
            .with_label(element.span),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoHeadElement>();
}
