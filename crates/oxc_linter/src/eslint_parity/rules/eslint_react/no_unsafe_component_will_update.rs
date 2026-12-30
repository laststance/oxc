use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    context::{ContextHost, LintContext},
    eslint_parity::utils::eslint_react::lifecycle_methods,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUnsafeComponentWillUpdate;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `UNSAFE_componentWillUpdate` in class components.
    ///
    /// ### Why is this bad?
    ///
    /// React may call `componentWillUpdate` for a render that it never shows, so side effects in it can
    /// run too often. Put side effects in `componentDidUpdate`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// class Profile extends React.Component {
    ///   UNSAFE_componentWillUpdate() {
    ///     this.load();
    ///   }
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// class Profile extends React.Component {
    ///   componentDidUpdate() {
    ///     this.load();
    ///   }
    /// }
    /// ```
    NoUnsafeComponentWillUpdate,
    eslint_react,
    correctness,
    alias = "x-no-unsafe-component-will-update",
    version = "1.100.0",
    short_description = "Disallow `UNSAFE_componentWillUpdate` in class components.",
);

impl Rule for NoUnsafeComponentWillUpdate {
    fn run_once(&self, ctx: &LintContext) {
        for (_, method) in lifecycle_methods("UNSAFE_componentWillUpdate", ctx) {
            ctx.diagnostic(
                OxcDiagnostic::warn("Do not use 'UNSAFE_componentWillUpdate'.")
                    .with_label(method.span()),
            );
        }
    }

    fn should_run(&self, ctx: &ContextHost) -> bool {
        ctx.source_text().contains("UNSAFE_componentWillUpdate")
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnsafeComponentWillUpdate>();
}
