use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    context::{ContextHost, LintContext},
    eslint_parity::utils::eslint_react::lifecycle_methods,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUnsafeComponentWillMount;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `UNSAFE_componentWillMount` in class components.
    ///
    /// ### Why is this bad?
    ///
    /// React calls `componentWillMount` more than once with concurrent rendering, so work in it can run
    /// twice. Set the state in the constructor, and put side effects in `componentDidMount`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// class Profile extends React.Component {
    ///   UNSAFE_componentWillMount() {
    ///     this.load();
    ///   }
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// class Profile extends React.Component {
    ///   componentDidMount() {
    ///     this.load();
    ///   }
    /// }
    /// ```
    NoUnsafeComponentWillMount,
    eslint_react,
    correctness,
    alias = "x-no-unsafe-component-will-mount",
    version = "1.100.0",
    short_description = "Disallow `UNSAFE_componentWillMount` in class components.",
);

impl Rule for NoUnsafeComponentWillMount {
    fn run_once(&self, ctx: &LintContext) {
        for (_, method) in lifecycle_methods("UNSAFE_componentWillMount", ctx) {
            ctx.diagnostic(
                OxcDiagnostic::warn("Do not use 'UNSAFE_componentWillMount'.")
                    .with_label(method.span()),
            );
        }
    }

    fn should_run(&self, ctx: &ContextHost) -> bool {
        ctx.source_text().contains("UNSAFE_componentWillMount")
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnsafeComponentWillMount>();
}
