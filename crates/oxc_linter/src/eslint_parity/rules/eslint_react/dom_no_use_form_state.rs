use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::eslint_react_dom::{
        ImportFix, import_fix, import_source, is_react_at_least, is_react_dom_call,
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
            || is_react_at_least(ctx, "19.0.0") != Some(true)
        {
            return;
        }
        let diagnostic =
            OxcDiagnostic::warn("[Deprecated] Use 'useActionState' from 'react' package instead.")
                .with_label(call.span);
        let import = import_fix(ctx, "useActionState", import_source(ctx));
        if matches!(import, ImportFix::Conflict) {
            return ctx.diagnostic(diagnostic);
        }
        ctx.diagnostic_with_fix(diagnostic, |fixer| {
            let fixer = fixer.for_multifix();
            let callee = call.callee.without_parentheses().span();
            let replace = fixer.replace(callee, "useActionState");
            let fix = match import {
                ImportFix::Add { at, text } => {
                    let mut fix = fixer.new_fix_with_capacity(2);
                    fix.push(fixer.insert_text_before_range(Span::empty(at), text));
                    fix.push(replace);
                    fix
                }
                ImportFix::Exists | ImportFix::Conflict => replace,
            };
            fix.with_message("Use `useActionState` instead.")
        });
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<DomNoUseFormState>();
}
