use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::{ContextHost, LintContext},
    eslint_parity::utils::eslint_react::is_set_state_in_lifecycle,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoSetStateInComponentDidUpdate;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `this.setState` directly in `componentDidUpdate`. Calls in a callback are fine.
    ///
    /// ### Why is this bad?
    ///
    /// A state update in `componentDidUpdate` starts another render, which calls `componentDidUpdate`
    /// again. Without a check that is an endless loop. Compute the value while rendering instead.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// class Profile extends React.Component {
    ///   componentDidUpdate() {
    ///     this.setState({ name: this.props.name.toUpperCase() });
    ///   }
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// class Profile extends React.Component {
    ///   componentDidUpdate() {
    ///     this.request.then((name) => {
    ///       this.setState({ name });
    ///     });
    ///   }
    /// }
    /// ```
    NoSetStateInComponentDidUpdate,
    eslint_react,
    correctness,
    alias = "x-no-set-state-in-component-did-update",
    version = "1.100.0",
    short_description = "Disallow `this.setState` in `componentDidUpdate` outside of callbacks.",
);

impl Rule for NoSetStateInComponentDidUpdate {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if let AstKind::CallExpression(call) = node.kind()
            && is_set_state_in_lifecycle(node.kind(), "componentDidUpdate", ctx)
        {
            ctx.diagnostic(
                OxcDiagnostic::warn("Do not call `this.setState` in `componentDidUpdate` outside functions such as callbacks.")
                    .with_label(call.span),
            );
        }
    }

    fn should_run(&self, ctx: &ContextHost) -> bool {
        ctx.source_text().contains("componentDidUpdate")
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoSetStateInComponentDidUpdate>();
}
