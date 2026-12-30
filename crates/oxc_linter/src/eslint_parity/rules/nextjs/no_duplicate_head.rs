use oxc_ast::{
    AstKind,
    ast::{Expression, JSXChild},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::nextjs::{default_import_before, element_name},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoDuplicateHead;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows more than one `<Head />` in the custom document.
    ///
    /// ### Why is this bad?
    ///
    /// Next.js expects one `<Head />` there, and two give a broken page.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// import Document, { Head } from 'next/document'
    /// class A extends Document {
    ///   render() { return <div><Head /><Head /></div> }
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// import Document, { Head } from 'next/document'
    /// class A extends Document {
    ///   render() { return <div><Head /></div> }
    /// }
    /// ```
    NoDuplicateHead,
    nextjs,
    correctness,
    version = "1.100.0",
    short_description = "Disallow duplicate `<Head />` in the custom document.",
);

impl Rule for NoDuplicateHead {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::ReturnStatement(statement) = node.kind() else { return };
        // `node.argument.children`, which only JSX has
        let children = match statement.argument.as_ref().map(Expression::without_parentheses) {
            Some(Expression::JSXElement(element)) => &element.children,
            Some(Expression::JSXFragment(fragment)) => &fragment.children,
            _ => return,
        };
        let heads: Vec<&JSXChild<'a>> = children
            .iter()
            .filter(|child| {
                matches!(child, JSXChild::Element(child)
                    if element_name(&child.opening_element.name) == Some("Head"))
            })
            .collect();
        if heads.len() < 2 {
            return;
        }
        let Some(document) =
            default_import_before(ctx.nodes().program(), "next/document", statement.span.start)
        else {
            return;
        };
        let in_document_class = ctx.nodes().ancestor_kinds(node.id()).any(|ancestor| {
            matches!(ancestor, AstKind::Class(class)
                if class.is_declaration()
                    && matches!(class.heritage.as_ref().map(|heritage| heritage.expression.without_parentheses()),
                        Some(Expression::Identifier(name)) if name.name == document))
        });
        if !in_document_class {
            return;
        }
        for head in heads.into_iter().skip(1) {
            ctx.diagnostic(
                OxcDiagnostic::warn(
                    "Do not include multiple instances of `<Head/>`. See: https://nextjs.org/docs/messages/no-duplicate-head",
                )
                .with_label(head.span()),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoDuplicateHead>();
}
