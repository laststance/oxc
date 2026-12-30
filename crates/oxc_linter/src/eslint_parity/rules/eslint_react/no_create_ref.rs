use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;
use rustc_hash::FxHashSet;

use crate::{
    AstNode,
    context::{ContextHost, LintContext},
    eslint_parity::utils::eslint_react::{
        DEFAULT_COMPONENT_DETECTION_HINT, ancestors, function_components, hooks, is_api_call,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoCreateRef;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `createRef` in function components and Hooks.
    ///
    /// ### Why is this bad?
    ///
    /// `createRef` returns a new object on every call. A function component runs again for every render,
    /// so its ref is empty each time. `useRef` keeps the same object.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// import { createRef } from "react";
    ///
    /// function SearchBox() {
    ///   const inputRef = createRef();
    ///   return <input ref={inputRef} />;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// import { useRef } from "react";
    ///
    /// function SearchBox() {
    ///   const inputRef = useRef(null);
    ///   return <input ref={inputRef} />;
    /// }
    /// ```
    NoCreateRef,
    eslint_react,
    correctness,
    alias = "x-no-create-ref",
    version = "1.100.0",
    short_description = "Disallow `createRef` in function components and Hooks.",
);

impl Rule for NoCreateRef {
    fn run_once(&self, ctx: &LintContext) {
        let calls: Vec<_> = ctx
            .nodes()
            .iter()
            .map(AstNode::kind)
            .filter(|kind| is_api_call(*kind, "createRef", ctx))
            .collect();
        // Collecting the components costs more than looking for the calls
        if calls.is_empty() {
            return;
        }
        let functions: FxHashSet<_> = function_components(DEFAULT_COMPONENT_DETECTION_HINT, ctx)
            .iter()
            .map(|component| component.node.node_id())
            .chain(hooks(ctx).iter().map(|hook| hook.node.node_id()))
            .collect();
        for call in calls {
            if ancestors(call, ctx).any(|kind| functions.contains(&kind.node_id())) {
                ctx.diagnostic(
                    OxcDiagnostic::warn(
                        "Use 'useRef' instead of 'createRef' in function components and Hooks.",
                    )
                    .with_label(call.span()),
                );
            }
        }
    }

    fn should_run(&self, ctx: &ContextHost) -> bool {
        ctx.source_text().contains("createRef")
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoCreateRef>();
}
