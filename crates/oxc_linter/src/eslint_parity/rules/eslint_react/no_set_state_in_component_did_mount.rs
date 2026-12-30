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
pub struct NoSetStateInComponentDidMount;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `this.setState` directly in `componentDidMount`. Calls in a callback are fine.
    ///
    /// ### Why is this bad?
    ///
    /// A state update in `componentDidMount` renders the component a second time before the browser
    /// shows it. That is slow and can make the layout jump. Set the first state in the constructor.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// class Profile extends React.Component {
    ///   componentDidMount() {
    ///     this.setState({ name: this.props.name.toUpperCase() });
    ///   }
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// class Profile extends React.Component {
    ///   componentDidMount() {
    ///     this.subscription = subscribe((name) => {
    ///       this.setState({ name });
    ///     });
    ///   }
    /// }
    /// ```
    NoSetStateInComponentDidMount,
    eslint_react,
    correctness,
    alias = "x-no-set-state-in-component-did-mount",
    version = "1.100.0",
    short_description = "Disallow `this.setState` in `componentDidMount` outside of callbacks.",
);

impl Rule for NoSetStateInComponentDidMount {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if let AstKind::CallExpression(call) = node.kind()
            && is_set_state_in_lifecycle(node.kind(), "componentDidMount", ctx)
        {
            ctx.diagnostic(
                OxcDiagnostic::warn("Do not call `this.setState` in `componentDidMount` outside functions such as callbacks.")
                    .with_label(call.span),
            );
        }
    }

    fn should_run(&self, ctx: &ContextHost) -> bool {
        ctx.source_text().contains("componentDidMount")
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoSetStateInComponentDidMount>();
}
