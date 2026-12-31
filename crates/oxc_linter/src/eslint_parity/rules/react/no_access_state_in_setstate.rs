use oxc_ast::AstType;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        react::{Kind, Node},
        scope_manager::ScopeIndex,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoAccessStateInSetstate;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `this.state` in the first argument of `this.setState`.
    ///
    /// The rule also finds the state in a variable or in a method that the argument calls.
    ///
    /// ### Why is this bad?
    ///
    /// React can put several `setState` calls together. `this.state` still has the old value then, so one of the updates gets lost. A function gets the current state as its parameter.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// class Counter extends React.Component {
    ///   increment() {
    ///     this.setState({ value: this.state.value + 1 });
    ///   }
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// class Counter extends React.Component {
    ///   increment() {
    ///     this.setState((previous) => ({ value: previous.value + 1 }));
    ///   }
    /// }
    /// ```
    NoAccessStateInSetstate,
    react,
    correctness,
    version = "1.100.0",
    short_description = "Disallow `this.state` in the first argument of `this.setState`.",
);

/// Method that reads `this.state`, itself or through another method.
struct Method<'c, 'a> {
    /// `None` if the key is no plain name. The original matches those with each other.
    name: Option<&'c str>,
    state: Node<'c, 'a>,
}

/// Variable that gets its value from `this.state`.
struct Variable<'c, 'a> {
    name: Option<&'c str>,
    scope: ScopeIndex,
    state: Node<'c, 'a>,
}

impl Rule for NoAccessStateInSetstate {
    fn run_once(&self, ctx: &LintContext) {
        // Everything starts with `this.state` or `const { state } = this`
        if !ctx.nodes().contains(AstType::ThisExpression) {
            return;
        }
        let react = ctx.react();
        let mut methods: Vec<Method> = vec![];
        let mut variables: Vec<Variable> = vec![];
        let report = |state: Node| {
            ctx.diagnostic(
                OxcDiagnostic::warn(
                    "Use callback in setState when referencing the previous state.",
                )
                .with_label(state.span()),
            );
        };
        for node in react.nodes_of([
            Kind::CallExpression,
            Kind::MemberExpression,
            Kind::Identifier,
            Kind::ObjectPattern,
        ]) {
            match node.kind() {
                Kind::CallExpression if react.parent_class_component(node).is_some() => {
                    let name = node.get("callee").and_then(Node::name);
                    // A method that calls one of the known methods reads the state too
                    let method = node.ancestors().find(|it| it.is(Kind::MethodDefinition));
                    if let Some(method) = method
                        && name.is_some()
                    {
                        let states = methods.iter().filter(|known| known.name == name);
                        let new: Vec<Method> = states
                            .map(|known| Method { name: key_name(method), state: known.state })
                            .collect();
                        methods.extend(new);
                    }
                    if node.ancestors().any(|call| is_in_first_argument(call, node)) {
                        for method in methods.iter().filter(|method| method.name == name) {
                            report(method.state);
                        }
                    }
                }
                Kind::MemberExpression
                    if node.is_state_member() && react.parent_class_component(node).is_some() =>
                {
                    let user = node.ancestors().find_map(|current| {
                        if is_in_first_argument(current, node) {
                            return Some(User::SetState);
                        }
                        let parent = current.parent()?;
                        match current.kind() {
                            Kind::MethodDefinition => Some(User::Method(key_name(current))),
                            Kind::FunctionExpression if parent.get("key").is_some() => {
                                Some(User::Method(key_name(parent)))
                            }
                            Kind::VariableDeclarator => {
                                Some(User::Variable(current.get("id").and_then(Node::name)))
                            }
                            _ => None,
                        }
                    });
                    match user {
                        Some(User::SetState) => report(node),
                        Some(User::Method(name)) => methods.push(Method { name, state: node }),
                        Some(User::Variable(name)) => {
                            let scope = react.scope_of(node);
                            variables.push(Variable { name, scope, state: node });
                        }
                        None => {}
                    }
                }
                Kind::Identifier if !variables.is_empty() && is_value_or_object(node) => {
                    let calls =
                        node.ancestors().filter(|call| is_in_first_argument(*call, node)).count();
                    let scope = react.scope_of(node);
                    for _ in 0..calls {
                        for variable in &variables {
                            if variable.scope == scope && variable.name == node.name() {
                                report(variable.state);
                            }
                        }
                    }
                }
                // `const { state } = this`
                Kind::ObjectPattern => {
                    let init = node.parent().and_then(|parent| parent.get("init"));
                    if !init.is_some_and(|init| init.is(Kind::ThisExpression)) {
                        continue;
                    }
                    let keys = node.nodes("properties").filter_map(|property| property.get("key"));
                    for key in keys.filter(|key| key.name() == Some("state")) {
                        let scope = react.scope_of(node);
                        variables.push(Variable { name: key.name(), scope, state: key });
                    }
                }
                _ => {}
            }
        }
    }
}

/// What reads `this.state` first, seen from the inside out.
enum User<'c> {
    SetState,
    Method(Option<&'c str>),
    Variable(Option<&'c str>),
}

/// Name of the method that a member of a class or an object defines.
fn key_name<'c>(member: Node<'c, '_>) -> Option<&'c str> {
    member.get("key")?.name()
}

/// Whether a node calls `this.setState` and holds the other node in its first argument.
fn is_in_first_argument(call: Node, node: Node) -> bool {
    let is_set_state = call.is(Kind::CallExpression)
        && call.get("callee").is_some_and(|callee| {
            callee.property_name() == Some("setState")
                && callee.get("object").is_some_and(|object| object.is(Kind::ThisExpression))
        });
    is_set_state
        && call.list("arguments").next().flatten().is_some_and(|argument| {
            argument == node || node.ancestors().any(|ancestor| ancestor == argument)
        })
}

/// Whether an identifier is the value of a property or the object of a member expression, also as
/// a part of `a + b`.
fn is_value_or_object(node: Node) -> bool {
    let mut current = node;
    while let Some(parent) = current.parent().filter(|parent| parent.is(Kind::BinaryExpression)) {
        current = parent;
    }
    current.parent().is_some_and(|parent| {
        parent.get("value") == Some(current) || parent.get("object") == Some(current)
    })
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoAccessStateInSetstate>();
}
