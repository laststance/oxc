use std::cmp::Ordering;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        eslint_react::{argument, compare_react, parent},
        eslint_react_dom::{is_react_dom_call, report_replaced},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct DomNoRender;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Replaces `ReactDOM.render()` with `createRoot().render()`.
    ///
    /// ### Why is this bad?
    ///
    /// React 18 deprecated `render`, and React 19 removed it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import { render } from "react-dom";
    /// render(<App />, container);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import { createRoot } from "react-dom/client";
    /// createRoot(container).render(<App />);
    /// ```
    DomNoRender,
    eslint_react,
    correctness,
    fix = fix,
    version = "1.100.0",
    short_description = "Replace `render` with `createRoot().render`.",
);

impl Rule for DomNoRender {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::CallExpression(call) = node.kind() else { return };
        // The original skips the file without the word, and React before 18
        if !is_react_dom_call(&call.callee, ctx.nodes().program(), "render", &["ReactDOM"], false)
            || !ctx.source_text().contains("render")
            || compare_react("18.0.0", ctx).is_none_or(Ordering::is_lt)
        {
            return;
        }
        let diagnostic =
            OxcDiagnostic::warn("[Deprecated] Use 'createRoot(node).render()' instead.")
                .with_label(call.span);
        // The fix only swaps a plain statement with two values
        let (2, Some(element), Some(container)) =
            (call.arguments.len(), argument(call, 0), argument(call, 1))
        else {
            return ctx.diagnostic(diagnostic);
        };
        if !matches!(parent(node.kind(), ctx), AstKind::ExpressionStatement(_)) {
            return ctx.diagnostic(diagnostic);
        }
        let replacement = format!(
            "createRoot({}).render({})",
            ctx.source_range(container.without_parentheses().span()),
            ctx.source_range(element.without_parentheses().span())
        );
        report_replaced(
            diagnostic,
            ("createRoot", "react-dom/client"),
            (call.span, replacement),
            ctx,
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<DomNoRender>();
}
