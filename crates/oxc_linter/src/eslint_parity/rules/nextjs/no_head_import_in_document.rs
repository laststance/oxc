use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::nextjs::{after_pages, is_document},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoHeadImportInDocument;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows importing `next/head` in `pages/_document`.
    ///
    /// ### Why is this bad?
    ///
    /// The document has its own `<Head />`, from `next/document`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule, in `pages/_document.js`:
    /// ```jsx
    /// import Head from 'next/head'
    /// ```
    ///
    /// Examples of **correct** code for this rule, in `pages/_document.js`:
    /// ```jsx
    /// import { Head } from 'next/document'
    /// ```
    NoHeadImportInDocument,
    nextjs,
    correctness,
    version = "1.100.0",
    short_description = "Disallow `next/head` in `pages/_document`.",
);

impl Rule for NoHeadImportInDocument {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::ImportDeclaration(import) = node.kind() else { return };
        if import.source.value != "next/head" {
            return;
        }
        let filename = ctx.file_path().to_string_lossy();
        let Some(document) = after_pages(&filename).filter(|part| is_document(part)) else {
            return;
        };
        ctx.diagnostic(
            OxcDiagnostic::warn(format!(
                "`next/head` should not be imported in `pages{document}`. Use `<Head />` from `next/document` instead. See: https://nextjs.org/docs/messages/no-head-import-in-document"
            ))
            .with_label(import.span),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoHeadImportInDocument>();
}
