use std::cmp::Ordering;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        eslint_react::{compare_react, setting},
        eslint_react_dom::{is_react_dom_call, report_replaced},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct DomNoUseFormState;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Replaces `useFormState` from `react-dom` with `useActionState`.
    ///
    /// ### Why is this bad?
    ///
    /// React 19 deprecated `useFormState`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import { useFormState } from "react-dom";
    /// const [state, action] = useFormState(save, null);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import { useActionState } from "react";
    /// const [state, action] = useActionState(save, null);
    /// ```
    DomNoUseFormState,
    eslint_react,
    correctness,
    fix = fix,
    version = "1.100.0",
    short_description = "Replace `useFormState` with `useActionState`.",
);

impl Rule for DomNoUseFormState {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::CallExpression(call) = node.kind() else { return };
        // The original skips the file without the word, and React before 19
        if !is_react_dom_call(&call.callee, ctx.nodes().program(), "useFormState", &[], false)
            || !ctx.source_text().contains("useFormState")
            || compare_react("19.0.0", ctx).is_none_or(Ordering::is_lt)
        {
            return;
        }
        let diagnostic =
            OxcDiagnostic::warn("[Deprecated] Use 'useActionState' from 'react' package instead.")
                .with_label(call.span);
        let source = setting("importSource", ctx).unwrap_or("react");
        let callee = call.callee.without_parentheses().span();
        let name = "useActionState";
        report_replaced(diagnostic, (name, source), (callee, name.to_string()), ctx);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<DomNoUseFormState>();
}
