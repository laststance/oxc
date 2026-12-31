use std::{cell::RefCell, rc::Rc};

use oxc_ast::AstType;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::utils::react::{Kind, RuleComponents},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoSetState;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `this.setState` in React components.
    ///
    /// ### Why is this bad?
    ///
    /// An app that keeps its state in a store such as Redux gets a second place for state with each
    /// `this.setState` call. That makes it harder to see where a value comes from.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// class Hello extends React.Component {
    ///   rename() {
    ///     this.setState({ name: this.props.name });
    ///   }
    ///   render() {
    ///     return <div onClick={this.rename.bind(this)}>{this.state.name}</div>;
    ///   }
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// class Hello extends React.Component {
    ///   render() {
    ///     return <div>{this.props.name}</div>;
    ///   }
    /// }
    /// ```
    NoSetState,
    react,
    style,
    version = "1.100.0",
    short_description = "Disallow `this.setState` in React components.",
);

/// Calls that the rule found in one component.
#[derive(Default)]
struct Found {
    /// Two components can share a list, because the original reads it from the component around the
    /// call and stores it in the closest one.
    usages: Option<Rc<RefCell<Vec<Span>>>>,
}

impl Rule for NoSetState {
    fn run_once(&self, ctx: &LintContext) {
        // It only reports what starts with `this`
        if !ctx.nodes().contains(AstType::ThisExpression) {
            return;
        }
        let react = ctx.react();
        let mut components = RuleComponents::<Found>::new(react);
        for node in react.nodes_of([Kind::CallExpression]) {
            let Some(callee) = node.get("callee").filter(|it| it.is(Kind::MemberExpression)) else {
                continue;
            };
            if !callee.get("object").is_some_and(|object| object.is(Kind::ThisExpression))
                || callee.property_name() != Some("setState")
            {
                continue;
            }
            let now = node.enter();
            let usages = react
                .parent_component(node, now)
                .and_then(|component| components.get(component, now))
                .and_then(|component| components.data(component)?.usages.clone())
                .unwrap_or_default();
            usages.borrow_mut().push(callee.span());
            if let Some(found) = components.set(node, now) {
                found.usages = Some(usages);
            }
        }
        for component in react.components() {
            let found = components.data(react.node(component.node));
            let Some(usages) = found.and_then(|found| found.usages.as_ref()) else { continue };
            for usage in &*usages.borrow() {
                ctx.diagnostic(OxcDiagnostic::warn("Do not use setState").with_label(*usage));
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoSetState>();
}
