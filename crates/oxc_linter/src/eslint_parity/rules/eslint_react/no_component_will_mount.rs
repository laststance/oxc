use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    context::{ContextHost, LintContext},
    eslint_parity::utils::eslint_react::lifecycle_methods,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoComponentWillMount;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `componentWillMount` in class components, and renames it to `UNSAFE_componentWillMount`.
    ///
    /// ### Why is this bad?
    ///
    /// React calls `componentWillMount` more than once with concurrent rendering, so work in it can run
    /// twice. The name is deprecated. The prefix `UNSAFE_` keeps the behavior and shows the risk until
    /// you move the code to the constructor or to `componentDidMount`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// class Profile extends React.Component {
    ///   componentWillMount() {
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
    NoComponentWillMount,
    eslint_react,
    correctness,
    fix,
    alias = "x-no-component-will-mount",
    version = "1.100.0",
    short_description = "Replace `componentWillMount` with `UNSAFE_componentWillMount`.",
);

impl Rule for NoComponentWillMount {
    fn run_once(&self, ctx: &LintContext) {
        for (key, method) in lifecycle_methods("componentWillMount", ctx) {
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn("[Deprecated] Use 'UNSAFE_componentWillMount' instead.")
                    .with_label(method.span()),
                |fixer| fixer.replace(key, "UNSAFE_componentWillMount"),
            );
        }
    }

    fn should_run(&self, ctx: &ContextHost) -> bool {
        ctx.source_text().contains("componentWillMount")
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoComponentWillMount>();
}
