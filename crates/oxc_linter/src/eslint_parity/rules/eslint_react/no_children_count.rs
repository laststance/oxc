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
pub struct NoChildrenCount;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `Children.count` from the `react` package.
    ///
    /// ### Why is this bad?
    ///
    /// `Children.count` counts the elements a parent passes in, not what they render. The number
    /// changes when someone wraps the children in a component or a fragment, so code that depends
    /// on it breaks easily. Pass an array as a prop and read its `length` instead.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// import { Children } from "react";
    ///
    /// function RowList({ children }) {
    ///   return <h1>Total rows: {Children.count(children)}</h1>;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function RowList({ rows }) {
    ///   return <h1>Total rows: {rows.length}</h1>;
    /// }
    /// ```
    NoChildrenCount,
    eslint_react,
    restriction,
    alias = "x-no-children-count",
    version = "1.100.0",
    short_description = "Disallow `Children.count`.",
);

impl Rule for NoChildrenCount {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if let AstKind::StaticMemberExpression(_) | AstKind::TSQualifiedName(_) = node.kind()
            && let Some(span) = member_api_property(node.kind(), "Children.count", ctx)
        {
            ctx.diagnostic(
                OxcDiagnostic::warn("Using 'Children.count' is uncommon and can lead to fragile code. Use alternatives instead.")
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
    crate::eslint_parity::tests::test_recorded_cases::<NoChildrenCount>();
}
