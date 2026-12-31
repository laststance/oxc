use oxc_ast::{AstKind, ast::JSXChild};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes::specifiers_of,
        nextjs::{element_name, imports_before},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoTitleInDocumentHead;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `<title>` in the `<Head />` of `next/document`.
    ///
    /// ### Why is this bad?
    ///
    /// The document is rendered once for all pages. Each page sets its title with `next/head`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// import { Head } from 'next/document'
    /// const a = <Head><title>My page</title></Head>
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// import Head from 'next/head'
    /// const a = <Head><title>My page</title></Head>
    /// ```
    NoTitleInDocumentHead,
    nextjs,
    correctness,
    version = "1.100.0",
    short_description = "Disallow `<title>` in the document `<Head />`.",
);

impl Rule for NoTitleInDocumentHead {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXElement(element) = node.kind() else { return };
        if element_name(&element.opening_element.name) != Some("Head") {
            return;
        }
        // A `JSXIdentifier` named `title`, so not `<a.title>` or `<a:title>`
        let Some(title) = element.children.iter().find(|child| {
            matches!(child, JSXChild::Element(child)
                if element_name(&child.opening_element.name) == Some("title"))
        }) else {
            return;
        };
        let has_document_head =
            imports_before(ctx.nodes().program(), element.span.start).iter().any(|import| {
                import.source.value == "next/document"
                    && specifiers_of(import)
                        .iter()
                        .any(|specifier| specifier.local().name == "Head")
            });
        if has_document_head {
            ctx.diagnostic(
                OxcDiagnostic::warn(
                    "Do not use `<title>` element with `<Head />` component from `next/document`. Titles should defined at the page-level using `<Head />` from `next/head` instead. See: https://nextjs.org/docs/messages/no-title-in-document-head",
                )
                .with_label(title.span()),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoTitleInDocumentHead>();
}
