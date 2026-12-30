use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    context::{ContextHost, LintContext},
    eslint_parity::utils::eslint_react::lifecycle_methods,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoComponentWillUpdate;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `componentWillUpdate` in class components, and renames it to `UNSAFE_componentWillUpdate`.
    ///
    /// ### Why is this bad?
    ///
    /// React may call `componentWillUpdate` for a render that it never shows, so side effects in it can
    /// run too often. The name is deprecated. The prefix `UNSAFE_` keeps the behavior and shows the
    /// risk until you move the code to `componentDidUpdate`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// class Profile extends React.Component {
    ///   componentWillUpdate() {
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
    NoComponentWillUpdate,
    eslint_react,
    correctness,
    fix,
    alias = "x-no-component-will-update",
    version = "1.100.0",
    short_description = "Replace `componentWillUpdate` with `UNSAFE_componentWillUpdate`.",
);

impl Rule for NoComponentWillUpdate {
    fn run_once(&self, ctx: &LintContext) {
        for (key, method) in lifecycle_methods("componentWillUpdate", ctx) {
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn("[Deprecated] Use 'UNSAFE_componentWillUpdate' instead.")
                    .with_label(method.span()),
                |fixer| fixer.replace(key, "UNSAFE_componentWillUpdate"),
            );
        }
    }

    fn should_run(&self, ctx: &ContextHost) -> bool {
        ctx.source_text().contains("componentWillUpdate")
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoComponentWillUpdate>();
}
