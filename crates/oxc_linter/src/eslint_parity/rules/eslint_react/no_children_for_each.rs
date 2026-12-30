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
pub struct NoChildrenForEach;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `Children.forEach` from the `react` package.
    ///
    /// ### Why is this bad?
    ///
    /// `Children.forEach` only sees the elements a parent passes in, not what they render. Wrapping a
    /// child in a component or a fragment changes what the loop gets. Pass an array as a prop and loop
    /// over that instead.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// import { Children } from "react";
    ///
    /// function SeparatorList({ children }) {
    ///   const result = [];
    ///   Children.forEach(children, (child) => {
    ///     result.push(child, <hr />);
    ///   });
    ///   return result;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function SeparatorList({ items }) {
    ///   return items.map((item) => (
    ///     <Fragment key={item.id}>
    ///       {item.content}
    ///       <hr />
    ///     </Fragment>
    ///   ));
    /// }
    /// ```
    NoChildrenForEach,
    eslint_react,
    restriction,
    alias = "x-no-children-for-each",
    version = "1.100.0",
    short_description = "Disallow `Children.forEach`.",
);

impl Rule for NoChildrenForEach {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if let AstKind::StaticMemberExpression(_) | AstKind::TSQualifiedName(_) = node.kind()
            && let Some(span) = member_api_property(node.kind(), "Children.forEach", ctx)
        {
            ctx.diagnostic(
                OxcDiagnostic::warn("Using 'Children.forEach' is uncommon and can lead to fragile code. Use alternatives instead.")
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
    crate::eslint_parity::tests::test_recorded_cases::<NoChildrenForEach>();
}
