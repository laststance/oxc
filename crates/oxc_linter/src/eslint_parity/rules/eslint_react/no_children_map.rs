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
pub struct NoChildrenMap;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `Children.map` from the `react` package.
    ///
    /// ### Why is this bad?
    ///
    /// `Children.map` only sees the elements a parent passes in, not what they render. Wrapping a child
    /// in a component or a fragment changes what the callback gets. Pass an array as a prop and map
    /// that instead.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// import { Children } from "react";
    ///
    /// function RowList({ children }) {
    ///   return Children.map(children, (child) => <div className="row">{child}</div>);
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function RowList({ rows }) {
    ///   return rows.map((row) => (
    ///     <div className="row" key={row.id}>
    ///       {row.content}
    ///     </div>
    ///   ));
    /// }
    /// ```
    NoChildrenMap,
    eslint_react,
    restriction,
    alias = "x-no-children-map",
    version = "1.100.0",
    short_description = "Disallow `Children.map`.",
);

impl Rule for NoChildrenMap {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if let AstKind::StaticMemberExpression(_) | AstKind::TSQualifiedName(_) = node.kind()
            && let Some(span) = member_api_property(node.kind(), "Children.map", ctx)
        {
            ctx.diagnostic(
                OxcDiagnostic::warn("Using 'Children.map' is uncommon and can lead to fragile code. Use alternatives instead.")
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
    crate::eslint_parity::tests::test_recorded_cases::<NoChildrenMap>();
}
