use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::eslint_react_dom::{
        ImportFix, argument, es_parent, import_fix, is_react_at_least, is_react_dom_call,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct DomNoHydrate;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Replaces `ReactDOM.hydrate()` with `hydrateRoot()`.
    ///
    /// ### Why is this bad?
    ///
    /// React 18 deprecated `hydrate`, and React 19 removed it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import { hydrate } from "react-dom";
    /// hydrate(<App />, container);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import { hydrateRoot } from "react-dom/client";
    /// hydrateRoot(container, <App />);
    /// ```
    DomNoHydrate,
    eslint_react,
    correctness,
    fix = fix,
    version = "1.100.0",
    short_description = "Replace `hydrate` with `hydrateRoot`.",
);

impl Rule for DomNoHydrate {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::CallExpression(call) = node.kind() else { return };
        // The original skips the file without the word, and React before 18
        if !is_react_dom_call(&call.callee, ctx.nodes().program(), "hydrate", &[], false)
            || !ctx.source_text().contains("hydrate")
            || is_react_at_least(ctx, "18.0.0") != Some(true)
        {
            return;
        }
        let diagnostic =
            OxcDiagnostic::warn("[Deprecated] Use 'hydrateRoot()' instead.").with_label(call.span);
        // The fix only swaps a plain statement with two values
        let (2, Some(element), Some(container)) =
            (call.arguments.len(), argument(call, 0), argument(call, 1))
        else {
            return ctx.diagnostic(diagnostic);
        };
        if !es_parent(ctx, node.id())
            .is_some_and(|parent| matches!(parent.kind(), AstKind::ExpressionStatement(_)))
        {
            return ctx.diagnostic(diagnostic);
        }
        let import = import_fix(ctx, "hydrateRoot", "react-dom/client");
        if matches!(import, ImportFix::Conflict) {
            return ctx.diagnostic(diagnostic);
        }
        let replacement = format!(
            "hydrateRoot({}, {})",
            ctx.source_range(container.without_parentheses().span()),
            ctx.source_range(element.without_parentheses().span())
        );
        ctx.diagnostic_with_fix(diagnostic, |fixer| {
            let fixer = fixer.for_multifix();
            let replace = fixer.replace(call.span, replacement);
            let fix = match import {
                ImportFix::Add { at, text } => {
                    let mut fix = fixer.new_fix_with_capacity(2);
                    fix.push(fixer.insert_text_before_range(Span::empty(at), text));
                    fix.push(replace);
                    fix
                }
                ImportFix::Exists | ImportFix::Conflict => replace,
            };
            fix.with_message("Use `hydrateRoot` instead.")
        });
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<DomNoHydrate>();
}
