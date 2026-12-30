use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::{ContextHost, LintContext},
    eslint_parity::utils::eslint_react::member_api_property,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoChildrenToArray;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `Children.toArray` from the `react` package.
    ///
    /// ### Why is this bad?
    ///
    /// `Children.toArray` only sees the elements a parent passes in, not what they render, and it
    /// changes their keys. Code that sorts or filters the result breaks once someone wraps a child in a
    /// component. Pass an array as a prop instead.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// import { Children } from "react";
    ///
    /// function ReversedList({ children }) {
    ///   return Children.toArray(children).reverse();
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function ReversedList({ items }) {
    ///   return items.toReversed().map((item) => <li key={item.id}>{item.content}</li>);
    /// }
    /// ```
    NoChildrenToArray,
    eslint_react,
    restriction,
    alias = "x-no-children-to-array",
    version = "1.100.0",
    short_description = "Disallow `Children.toArray`.",
);

impl Rule for NoChildrenToArray {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if let AstKind::StaticMemberExpression(_) | AstKind::TSQualifiedName(_) = node.kind()
            && let Some(span) = member_api_property(node.kind(), "Children.toArray", ctx)
        {
            ctx.diagnostic(
                OxcDiagnostic::warn("Using 'Children.toArray' is uncommon and can lead to fragile code. Use alternatives instead.")
                    .with_label(span),
            );
        }
    }

    fn should_run(&self, ctx: &ContextHost) -> bool {
        ctx.source_text().contains("Children")
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoChildrenToArray>();
}
