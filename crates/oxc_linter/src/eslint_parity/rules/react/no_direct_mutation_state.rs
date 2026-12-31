use std::{cell::RefCell, rc::Rc};

use oxc_ast::AstType;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::utils::react::{Kind, Node, RuleComponents, Step},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoDirectMutationState;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows assignments to `this.state` and to its fields outside of the constructor.
    ///
    /// ### Why is this bad?
    ///
    /// React does not notice such a change, so it does not render the component again. A later `setState` can also overwrite the value.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// class Hello extends React.Component {
    ///   rename() {
    ///     this.state.name = "Bob";
    ///   }
    ///   render() {
    ///     return <div>{this.state.name}</div>;
    ///   }
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// class Hello extends React.Component {
    ///   rename() {
    ///     this.setState({ name: "Bob" });
    ///   }
    ///   render() {
    ///     return <div>{this.state.name}</div>;
    ///   }
    /// }
    /// ```
    NoDirectMutationState,
    react,
    correctness,
    version = "1.100.0",
    short_description = "Disallow direct changes of `this.state`.",
);

/// What the rule knows about one component at a point of the walk.
#[derive(Default)]
struct Found {
    is_in_constructor: bool,
    is_in_call: bool,
    /// Two components can share a list, because the original reads it from the component around the
    /// assignment and stores it in the closest one.
    mutations: Option<Rc<RefCell<Vec<Span>>>>,
}

impl Rule for NoDirectMutationState {
    fn run_once(&self, ctx: &LintContext) {
        // It only reports what starts with `this`
        if !ctx.nodes().contains(AstType::ThisExpression) {
            return;
        }
        let react = ctx.react();
        let mut components = RuleComponents::<Found>::new(react);
        let is_constructor = |node: Node| node.string("kind") == Some("constructor");
        for step in react.steps_of([
            Kind::MethodDefinition,
            Kind::CallExpression,
            Kind::AssignmentExpression,
            Kind::UpdateExpression,
        ]) {
            let (node, now, is_enter) = match step {
                Step::Enter(node) => (node, node.enter(), true),
                Step::Exit(node) => (node, node.exit(), false),
            };
            match node.kind() {
                Kind::MethodDefinition if is_constructor(node) => {
                    if let Some(found) = components.set(node, now) {
                        found.is_in_constructor = is_enter;
                    }
                }
                Kind::CallExpression => {
                    if let Some(found) = components.set(node, now) {
                        found.is_in_call = is_enter;
                    }
                }
                Kind::AssignmentExpression | Kind::UpdateExpression if is_enter => {
                    let is_assignment = node.is(Kind::AssignmentExpression);
                    let target = node.get(if is_assignment { "left" } else { "argument" });
                    let Some((target, object)) =
                        target.and_then(|target| Some((target, target.get("object")?)))
                    else {
                        continue;
                    };
                    let component = react
                        .parent_component(node, now)
                        .and_then(|component| components.get(component, now));
                    let Some(component) = component else { continue };
                    let found = components.data(component);
                    // Calls in the constructor can run later, so they count
                    if found.is_some_and(|found| found.is_in_constructor && !found.is_in_call) {
                        continue;
                    }
                    let state = outermost_member(target);
                    if !state.is_state_member() {
                        continue;
                    }
                    let mutations =
                        found.and_then(|found| found.mutations.clone()).unwrap_or_default();
                    let reported = if is_assignment { object } else { state };
                    mutations.borrow_mut().push(reported.span());
                    if let Some(found) = components.set(node, now) {
                        found.mutations = Some(mutations);
                    }
                }
                _ => {}
            }
        }
        for component in react.components() {
            let found = components.data(react.node(component.node));
            let Some(mutations) = found.and_then(|found| found.mutations.as_ref()) else {
                continue;
            };
            for mutation in &*mutations.borrow() {
                ctx.diagnostic(
                    OxcDiagnostic::warn("Do not mutate state directly. Use setState().")
                        .with_label(*mutation),
                );
            }
        }
    }
}

/// `this.state` in `this.state.a.b`.
fn outermost_member<'c, 'a>(node: Node<'c, 'a>) -> Node<'c, 'a> {
    let mut node = node;
    while let Some(object) = node.get("object")
        && object.get("property").is_some()
    {
        node = object;
    }
    node
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoDirectMutationState>();
}
