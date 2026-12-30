use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    context::{ContextHost, LintContext},
    eslint_parity::utils::eslint_react::lifecycle_methods,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoComponentWillReceiveProps;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `componentWillReceiveProps` in class components, and renames it to `UNSAFE_componentWillReceiveProps`.
    ///
    /// ### Why is this bad?
    ///
    /// React may call `componentWillReceiveProps` for a render that it never shows, so side effects in
    /// it can run too often. The name is deprecated. The prefix `UNSAFE_` keeps the behavior and shows
    /// the risk until you move the code to `componentDidUpdate`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// class Profile extends React.Component {
    ///   componentWillReceiveProps() {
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
    NoComponentWillReceiveProps,
    eslint_react,
    correctness,
    fix,
    alias = "x-no-component-will-receive-props",
    version = "1.100.0",
    short_description =
        "Replace `componentWillReceiveProps` with `UNSAFE_componentWillReceiveProps`.",
);

impl Rule for NoComponentWillReceiveProps {
    fn run_once(&self, ctx: &LintContext) {
        for (key, method) in lifecycle_methods("componentWillReceiveProps", ctx) {
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn("[Deprecated] Use 'UNSAFE_componentWillReceiveProps' instead.")
                    .with_label(method.span()),
                |fixer| fixer.replace(key, "UNSAFE_componentWillReceiveProps"),
            );
        }
    }

    fn should_run(&self, ctx: &ContextHost) -> bool {
        ctx.source_text().contains("componentWillReceiveProps")
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoComponentWillReceiveProps>();
}
