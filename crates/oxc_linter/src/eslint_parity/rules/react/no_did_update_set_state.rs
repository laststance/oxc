use oxc_macros::declare_oxc_lint;
use serde::Deserialize;

use crate::{
    context::LintContext,
    eslint_parity::utils::react::{LATEST, react_version, report_set_state_in},
    rule::{DefaultRuleConfig, Rule},
    utils::AllowedOrDisallowInFunc,
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoDidUpdateSetState(AllowedOrDisallowInFunc);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `this.setState` in `componentDidUpdate`.
    ///
    /// Functions inside of `componentDidUpdate` may call it. The option `disallow-in-func` forbids that too.
    ///
    /// ### Why is this bad?
    ///
    /// React has just updated the component when `componentDidUpdate` runs. A `setState` there updates it once more, and without a condition this never ends.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// class Hello extends React.Component {
    ///   componentDidUpdate() {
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
    ///   componentDidUpdate() {
    ///     this.props.onChange((name) => {
    ///       this.setState({ name });
    ///     });
    ///   }
    ///   render() {
    ///     return <div>Hello {this.state.name}</div>;
    ///   }
    /// }
    /// ```
    NoDidUpdateSetState,
    react,
    correctness,
    config = AllowedOrDisallowInFunc,
    version = "1.100.0",
    short_description = "Disallow `this.setState` in `componentDidUpdate`.",
);

impl Rule for NoDidUpdateSetState {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        DefaultRuleConfig::<Self>::from_value(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        let version = react_version(ctx);
        // The original turns itself off for React 16.3 and later, but only if a setting names it
        if version >= (16, 3, 0) && version != LATEST {
            return;
        }
        report_set_state_in(ctx, &["componentDidUpdate"], &self.0);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoDidUpdateSetState>();
}
