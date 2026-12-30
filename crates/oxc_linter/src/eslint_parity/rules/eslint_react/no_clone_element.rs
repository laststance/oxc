use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::{ContextHost, LintContext},
    eslint_parity::utils::eslint_react::is_api_call,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoCloneElement;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `cloneElement`.
    ///
    /// ### Why is this bad?
    ///
    /// A component that clones its children changes their props behind the back of the parent. That is
    /// hard to trace, and it breaks when a child is wrapped in another component. Use a render
    /// function, a context or a custom Hook to pass data instead.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// import { cloneElement } from "react";
    ///
    /// const element = cloneElement(<Row title="Cabbage" />, { isHighlighted: true });
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// const element = <Row title="Cabbage" isHighlighted />;
    /// ```
    NoCloneElement,
    eslint_react,
    restriction,
    alias = "x-no-clone-element",
    version = "1.100.0",
    short_description = "Disallow `cloneElement`.",
);

impl Rule for NoCloneElement {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if let AstKind::CallExpression(call) = node.kind()
            && is_api_call(node.kind(), "cloneElement", ctx)
        {
            ctx.diagnostic(
                OxcDiagnostic::warn("Using 'cloneElement' is uncommon and can lead to fragile code. Use alternatives instead.")
                    .with_label(call.span),
            );
        }
    }

    fn should_run(&self, ctx: &ContextHost) -> bool {
        ctx.source_text().contains("cloneElement")
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoCloneElement>();
}
