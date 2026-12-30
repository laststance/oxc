use oxc_ast::{AstKind, ast::Class};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;
use rustc_hash::FxHashSet;

use crate::{
    AstNode,
    context::{ContextHost, LintContext},
    eslint_parity::utils::eslint_react::{
        DEFAULT_COMPONENT_DETECTION_HINT, ancestors, class_components, function_components, hooks,
        is_api_call,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoNestedLazyComponentDeclarations;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `lazy(() => import(...))` inside of a component or a Hook.
    ///
    /// ### Why is this bad?
    ///
    /// Every render makes a new lazy component. React then loads it again and resets the state of
    /// everything below it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// import { lazy } from "react";
    ///
    /// function Editor() {
    ///   const Preview = lazy(() => import("./Preview"));
    ///   return <Preview />;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// import { lazy } from "react";
    ///
    /// const Preview = lazy(() => import("./Preview"));
    ///
    /// function Editor() {
    ///   return <Preview />;
    /// }
    /// ```
    NoNestedLazyComponentDeclarations,
    eslint_react,
    correctness,
    alias = "x-no-nested-lazy-component-declarations",
    version = "1.100.0",
    short_description = "Disallow lazy components declared inside other components or Hooks.",
);

impl Rule for NoNestedLazyComponentDeclarations {
    fn run_once(&self, ctx: &LintContext) {
        // One call can hold several imports
        let mut seen = FxHashSet::default();
        let calls: Vec<_> = ctx
            .nodes()
            .iter()
            .map(AstNode::kind)
            .filter(|kind| matches!(kind, AstKind::ImportExpression(_)))
            .filter_map(|node| ancestors(node, ctx).find(|kind| is_api_call(*kind, "lazy", ctx)))
            .filter(|call| seen.insert(call.node_id()))
            .collect();
        if calls.is_empty() {
            return;
        }
        let parents: FxHashSet<_> = function_components(DEFAULT_COMPONENT_DETECTION_HINT, ctx)
            .iter()
            .map(|component| component.node.node_id())
            .chain(hooks(ctx).iter().map(|hook| hook.node.node_id()))
            .chain(class_components(ctx).map(Class::node_id))
            .collect();
        for call in calls {
            if ancestors(call, ctx).any(|kind| parents.contains(&kind.node_id())) {
                ctx.diagnostic(
                    OxcDiagnostic::warn("Do not declare lazy components that wrap dynamic imports inside other components or hooks. Instead, always declare them at the top level of your module.")
                        .with_label(call.span()),
                );
            }
        }
    }

    fn should_run(&self, ctx: &ContextHost) -> bool {
        ctx.source_text().contains("lazy")
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoNestedLazyComponentDeclarations>();
}
