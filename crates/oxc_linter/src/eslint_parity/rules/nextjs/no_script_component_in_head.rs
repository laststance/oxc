use oxc_ast::{AstKind, ast::JSXChild};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::nextjs::{element_name, imports_before},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoScriptComponentInHead;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `<Script />` of `next/script` in the `<Head />` of `next/head`.
    ///
    /// ### Why is this bad?
    ///
    /// The component only works outside of `<Head />`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// import Head from 'next/head'
    /// const a = <Head><Script src="/a.js" /></Head>
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// import Head from 'next/head'
    /// const a = <><Head /><Script src="/a.js" /></>
    /// ```
    NoScriptComponentInHead,
    nextjs,
    correctness,
    version = "1.100.0",
    short_description = "Disallow `next/script` in `next/head`.",
);

impl Rule for NoScriptComponentInHead {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXElement(element) = node.kind() else { return };
        if element_name(&element.opening_element.name) != Some("Head")
            || !element.children.iter().any(|child| {
                matches!(child, JSXChild::Element(child)
                    if element_name(&child.opening_element.name) == Some("Script"))
            })
        {
            return;
        }
        let has_next_head = imports_before(ctx.nodes().program(), element.span.start)
            .iter()
            .any(|import| import.source.value == "next/head");
        if has_next_head {
            ctx.diagnostic(
                OxcDiagnostic::warn(
                    "`next/script` should not be used in `next/head` component. Move `<Script />` outside of `<Head>` instead. See: https://nextjs.org/docs/messages/no-script-component-in-head",
                )
                .with_label(element.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoScriptComponentInHead>();
}
