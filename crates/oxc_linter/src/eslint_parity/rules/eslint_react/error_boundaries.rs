use rustc_hash::FxHashSet;

use oxc_ast::{AstKind, ast::TryStatement};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::{ContextHost, LintContext},
    eslint_parity::utils::{
        eslint_react::{
            DEFAULT_COMPONENT_DETECTION_HINT, DetectionHint, ancestors, function_components, hooks,
            is_api_call, is_jsx_like,
        },
        eslint_react_values::{enclosing_try, return_expressions},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct ErrorBoundaries;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports `try` blocks in components and Hooks that return JSX or call `use`.
    ///
    /// ### Why is this bad?
    ///
    /// JSX only describes an element. React renders it later, when the `try` block is long over, so
    /// `catch` never sees an error of that component. `use` throws on purpose while it waits. An Error
    /// Boundary catches both.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function Page() {
    ///   try {
    ///     return <Profile />;
    ///   } catch {
    ///     return <p>Something went wrong</p>;
    ///   }
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function Page() {
    ///   return (
    ///     <ErrorBoundary fallback={<p>Something went wrong</p>}>
    ///       <Profile />
    ///     </ErrorBoundary>
    ///   );
    /// }
    /// ```
    ErrorBoundaries,
    eslint_react,
    correctness,
    alias = "x-error-boundaries",
    version = "1.100.0",
    short_description = "Validate the usage of Error Boundaries instead of `try`.",
);

/// Values that a component may return from a `try` block, because they render nothing.
const HINT: DetectionHint = DetectionHint::DO_NOT_INCLUDE_JSX_WITH_NULL_VALUE
    .union(DetectionHint::DO_NOT_INCLUDE_JSX_WITH_NUMBER_VALUE)
    .union(DetectionHint::DO_NOT_INCLUDE_JSX_WITH_BIG_INT_VALUE)
    .union(DetectionHint::DO_NOT_INCLUDE_JSX_WITH_STRING_VALUE)
    .union(DetectionHint::DO_NOT_INCLUDE_JSX_WITH_BOOLEAN_VALUE)
    .union(DetectionHint::DO_NOT_INCLUDE_JSX_WITH_EMPTY_ARRAY_VALUE);

impl Rule for ErrorBoundaries {
    fn run_once(&self, ctx: &LintContext<'_>) {
        if !ctx.nodes().iter().any(|node| matches!(node.kind(), AstKind::TryStatement(_))) {
            return;
        }
        let functions: Vec<_> = function_components(DEFAULT_COMPONENT_DETECTION_HINT, ctx)
            .iter()
            .map(|component| component.node)
            .chain(hooks(ctx).iter().map(|hook| hook.node))
            .collect();
        let ids: FxHashSet<_> = functions.iter().map(AstKind::node_id).collect();
        // One `try` statement gets one report, and a call of `use` counts more than JSX
        let mut reported = FxHashSet::default();
        let mut report = |statement: &TryStatement<'_>, message: &'static str| {
            if reported.insert(statement.node_id()) {
                ctx.diagnostic(OxcDiagnostic::warn(message).with_label(statement.span));
            }
        };
        for node in ctx.nodes() {
            if is_api_call(node.kind(), "use", ctx)
                && let Some(statement) = enclosing_try(node.kind(), ctx)
                && ancestors(AstKind::TryStatement(statement), ctx)
                    .any(|above| ids.contains(&above.node_id()))
            {
                report(
                    statement,
                    "Use an Error Boundary instead of try/catch around the 'use' hook. The 'use' hook suspends the component, and its errors can only be caught by Error Boundaries.",
                );
            }
        }
        for value in functions.iter().flat_map(|function| return_expressions(*function, ctx)) {
            if is_jsx_like(value, HINT, ctx)
                && let Some(statement) = enclosing_try(value, ctx)
            {
                report(
                    statement,
                    "Use an Error Boundary to catch errors in child components. Try/catch can't catch errors during React's rendering process.",
                );
            }
        }
    }

    fn should_run(&self, ctx: &ContextHost) -> bool {
        ctx.source_text().contains("try")
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ErrorBoundaries>();
}
