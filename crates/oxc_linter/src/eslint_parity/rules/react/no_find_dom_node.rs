use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{react::Kind, react_presence::may_name},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoFindDomNode;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows calls of `findDOMNode`.
    ///
    /// ### Why is this bad?
    ///
    /// `findDOMNode` does not work with function components, and React 19 removed it. A ref gives the DOM node too.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// class MyComponent extends React.Component {
    ///   componentDidMount() {
    ///     findDOMNode(this).scrollIntoView();
    ///   }
    ///   render() {
    ///     return <div />;
    ///   }
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// class MyComponent extends React.Component {
    ///   componentDidMount() {
    ///     this.node.scrollIntoView();
    ///   }
    ///   render() {
    ///     return <div ref={(node) => (this.node = node)} />;
    ///   }
    /// }
    /// ```
    NoFindDomNode,
    react,
    correctness,
    version = "1.100.0",
    short_description = "Disallow calls of `findDOMNode`.",
);

impl Rule for NoFindDomNode {
    fn run_once(&self, ctx: &LintContext) {
        if !may_name("findDOMNode", ctx) {
            return;
        }
        for call in ctx.react().nodes_of([Kind::CallExpression]) {
            let Some(callee) = call.get("callee") else { continue };
            if [callee.name(), callee.property_name()].contains(&Some("findDOMNode")) {
                ctx.diagnostic(
                    OxcDiagnostic::warn("Do not use findDOMNode. It doesn’t work with function components and is deprecated in StrictMode. See https://reactjs.org/docs/react-dom.html#finddomnode")
                        .with_label(callee.span()),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoFindDomNode>();
}
