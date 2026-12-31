use oxc_macros::declare_oxc_lint;
use serde::Deserialize;

use crate::{
    context::LintContext,
    eslint_parity::utils::react::{react_version, report_set_state_in},
    rule::{DefaultRuleConfig, Rule},
    utils::AllowedOrDisallowInFunc,
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoWillUpdateSetState(AllowedOrDisallowInFunc);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `this.setState` in `componentWillUpdate`, and in `UNSAFE_componentWillUpdate` since React 16.3.
    ///
    /// Functions inside of `componentWillUpdate` may call it. The option `disallow-in-func` forbids that too.
    ///
    /// ### Why is this bad?
    ///
    /// `componentWillUpdate` runs right before an update. A `setState` there asks for another one, and the component can end up in a state that nobody expects.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// class Hello extends React.Component {
    ///   componentWillUpdate() {
    ///     this.setState({ name: this.props.name.toUpperCase() });
    ///   }
    ///   render() {
    ///     return <div>Hello {this.state.name}</div>;
    ///   }
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// class Hello extends React.Component {
    ///   componentWillUpdate() {
    ///     this.props.onChange((name) => {
    ///       this.setState({ name });
    ///     });
    ///   }
    ///   render() {
    ///     return <div>Hello {this.state.name}</div>;
    ///   }
    /// }
    /// ```
    NoWillUpdateSetState,
    react,
    correctness,
    config = AllowedOrDisallowInFunc,
    version = "1.100.0",
    short_description = "Disallow `this.setState` in `componentWillUpdate`.",
);

impl Rule for NoWillUpdateSetState {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        DefaultRuleConfig::<Self>::from_value(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        // The `UNSAFE_` names came with React 16.3
        let has_unsafe_name = react_version(ctx) >= (16, 3, 0);
        let methods = ["componentWillUpdate", "UNSAFE_componentWillUpdate"];
        report_set_state_in(ctx, &methods[..=usize::from(has_unsafe_name)], &self.0);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoWillUpdateSetState>();
}
