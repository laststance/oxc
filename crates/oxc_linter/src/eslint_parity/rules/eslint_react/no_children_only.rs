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
pub struct NoChildrenOnly;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `Children.only` from the `react` package.
    ///
    /// ### Why is this bad?
    ///
    /// `Children.only` throws if a component gets anything but one element. The parent cannot see that
    /// rule in the props, and it breaks as soon as someone adds text or a second child. Take the
    /// element as a named prop or call a render function instead.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// import { Children, cloneElement } from "react";
    ///
    /// function Selectable({ children }) {
    ///   return cloneElement(Children.only(children), { role: "option" });
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function Selectable({ renderItem }) {
    ///   return renderItem({ role: "option" });
    /// }
    /// ```
    NoChildrenOnly,
    eslint_react,
    restriction,
    alias = "x-no-children-only",
    version = "1.100.0",
    short_description = "Disallow `Children.only`.",
);

impl Rule for NoChildrenOnly {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if let AstKind::StaticMemberExpression(_) | AstKind::TSQualifiedName(_) = node.kind()
            && let Some(span) = member_api_property(node.kind(), "Children.only", ctx)
        {
            ctx.diagnostic(
                OxcDiagnostic::warn("Using 'Children.only' is uncommon and can lead to fragile code. Use alternatives instead.")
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
    crate::eslint_parity::tests::test_recorded_cases::<NoChildrenOnly>();
}
