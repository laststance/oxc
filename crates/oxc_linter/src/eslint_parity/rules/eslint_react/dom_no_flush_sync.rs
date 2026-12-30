use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode, context::LintContext, eslint_parity::utils::eslint_react_dom::is_react_dom_call,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct DomNoFlushSync;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `flushSync` from `react-dom`.
    ///
    /// ### Why is this bad?
    ///
    /// `flushSync` forces React to update the DOM at once, which can hurt performance.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import { flushSync } from "react-dom";
    /// flushSync(() => setCount(1));
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// setCount(1);
    /// ```
    DomNoFlushSync,
    eslint_react,
    perf,
    version = "1.100.0",
    short_description = "Disallow `flushSync`.",
);

impl Rule for DomNoFlushSync {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::CallExpression(call) = node.kind() else { return };
        // The original skips a file that never spells the name out
        if is_react_dom_call(&call.callee, ctx.nodes().program(), "flushSync", &[], false)
            && ctx.source_text().contains("flushSync")
        {
            ctx.diagnostic(
                OxcDiagnostic::warn(
                    "Using 'flushSync' is uncommon and can hurt the performance of your app.",
                )
                .with_label(call.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<DomNoFlushSync>();
}
