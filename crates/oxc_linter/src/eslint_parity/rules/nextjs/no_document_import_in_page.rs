use std::path::MAIN_SEPARATOR;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct NoDocumentImportInPage;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows imports of `next/document` outside of `pages/_document.js`.
    ///
    /// ### Why is this bad?
    ///
    /// Next.js only renders `<Document />` from that file. In another one, it fails or does nothing.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// // pages/index.js
    /// import Document from "next/document";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// // pages/_document.js
    /// import Document from "next/document";
    /// ```
    NoDocumentImportInPage,
    nextjs,
    correctness,
    version = "1.100.0",
    short_description = "Prevent importing `next/document` outside of `pages/_document.js`.",
);

impl Rule for NoDocumentImportInPage {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::ImportDeclaration(import) = node.kind() else { return };
        if import.source.value != "next/document" {
            return;
        }
        let filename = ctx.file_path().to_string_lossy();
        // The whole name counts if it has no `pages`
        let page = filename.rsplit("pages").next().unwrap_or_default();
        let is_document = page
            .strip_prefix(['/', MAIN_SEPARATOR])
            .is_some_and(|name| name.starts_with("_document"));
        if is_document {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn("`<Document />` from `next/document` should not be imported outside of `pages/_document.js`. See: https://nextjs.org/docs/messages/no-document-import-in-page")
                .with_label(import.span),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoDocumentImportInPage>();
}
