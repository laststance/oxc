use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::{ContextHost, LintContext},
    eslint_parity::utils::eslint_react::{
        ancestors, is_api, is_class_component, is_this_set_state_call,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoAccessStateInSetstate;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `this.state` inside a `this.setState` call.
    ///
    /// ### Why is this bad?
    ///
    /// React can group several state updates. `this.state` still holds the old value then, so an update
    /// that reads it gets lost. Pass a function to `setState` and use its first parameter.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// class Counter extends React.Component {
    ///   increment = () => this.setState({ count: this.state.count + 1 });
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// class Counter extends React.Component {
    ///   increment = () => this.setState((state) => ({ count: state.count + 1 }));
    /// }
    /// ```
    NoAccessStateInSetstate,
    eslint_react,
    correctness,
    alias = "x-no-access-state-in-setstate",
    version = "1.100.0",
    short_description = "Disallow `this.state` inside `setState` calls.",
);

impl Rule for NoAccessStateInSetstate {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::StaticMemberExpression(member) = node.kind() else { return };
        if !is_api(node.kind(), "this.state", ctx) {
            return;
        }
        // The class around the call counts, which can be another one than the class around `node`
        let is_in_set_state = ancestors(node.kind(), ctx)
            .find(|kind| is_this_set_state_call(*kind))
            .and_then(|call| ancestors(call, ctx).find(|kind| matches!(kind, AstKind::Class(_))))
            .is_some_and(|kind| matches!(kind, AstKind::Class(class) if is_class_component(class)));
        if is_in_set_state {
            ctx.diagnostic(
                OxcDiagnostic::warn("Do not access 'this.state' within 'setState'. Use the update function instead.")
                    .with_label(member.span),
            );
        }
    }

    fn should_run(&self, ctx: &ContextHost) -> bool {
        ctx.source_text().contains("setState")
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoAccessStateInSetstate>();
}
