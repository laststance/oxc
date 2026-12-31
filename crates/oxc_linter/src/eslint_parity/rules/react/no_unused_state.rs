use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_str::CompactStr;
use rustc_hash::FxHashSet;

use crate::{
    context::LintContext,
    eslint_parity::utils::react::{Kind, Node, React, Step},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUnusedState;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows fields of the state that the component never reads.
    ///
    /// The rule gives up on a component if it passes `this.state` on as a whole.
    ///
    /// ### Why is this bad?
    ///
    /// A field that nothing reads is left over from an old version or has a typo in its name.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// class MyComponent extends React.Component {
    ///   state = { foo: 0 };
    ///   render() {
    ///     return <SomeComponent />;
    ///   }
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// class MyComponent extends React.Component {
    ///   state = { foo: 0 };
    ///   render() {
    ///     return <SomeComponent foo={this.state.foo} />;
    ///   }
    /// }
    /// ```
    NoUnusedState,
    react,
    correctness,
    version = "1.100.0",
    short_description = "Disallow fields of the state that nothing reads.",
);

/// What the rule knows about the component that the walk is in.
#[derive(Default)]
struct Class<'c, 'a> {
    fields: Vec<Node<'c, 'a>>,
    used: FxHashSet<CompactStr>,
    /// Variables of the current method that stand for `this.state`. `None` outside of methods.
    aliases: Option<FxHashSet<CompactStr>>,
}

impl Rule for NoUnusedState {
    fn run_once(&self, ctx: &LintContext) {
        if !ctx.may_have_components() {
            return;
        }
        let react = ctx.react();
        if !react.has_class_component() {
            return;
        }
        // Turns to `None` when the state leaves the component, because then anything can read it
        let mut current: Option<Class> = None;
        for step in react.steps() {
            match step {
                Step::Enter(node) => {
                    let is_component = match node.kind() {
                        Kind::ClassDeclaration | Kind::ClassExpression => {
                            react.is_es6_component(node)
                        }
                        Kind::ObjectExpression => react.is_es5_component(node),
                        _ => false,
                    };
                    if is_component {
                        current = Some(Class::default());
                    } else if let Some(class) = &mut current
                        && class.loses_state_at(react, node)
                    {
                        current = None;
                    }
                }
                Step::Exit(node) => {
                    let is_end = match node.kind() {
                        Kind::ClassDeclaration | Kind::ClassExpression => true,
                        Kind::ObjectExpression => current.is_some() && react.is_es5_component(node),
                        Kind::MethodDefinition | Kind::PropertyDefinition => {
                            if let Some(class) = &mut current {
                                class.exit_member(node);
                            }
                            false
                        }
                        _ => false,
                    };
                    if is_end && let Some(class) = current.take() {
                        class.report_unused(ctx);
                    }
                }
            }
        }
    }
}

impl<'c, 'a> Class<'c, 'a> {
    /// Looks at a node inside of the component.
    ///
    /// @returns Whether the state leaves the component here, so that the rule has to give up.
    fn loses_state_at(&mut self, react: React<'c, 'a>, node: Node<'c, 'a>) -> bool {
        match node.kind() {
            Kind::CallExpression => self.visit_call(node),
            Kind::PropertyDefinition => self.visit_field(react, node),
            Kind::MethodDefinition => self.aliases = Some(FxHashSet::default()),
            Kind::FunctionExpression => self.visit_function(react, node),
            Kind::AssignmentExpression => {
                if let (Some(left), Some(right)) = (node.get("left"), node.get("right")) {
                    self.visit_assignment(react, left.unwrap_as(), right.unwrap_as());
                }
            }
            Kind::VariableDeclarator => {
                if let (Some(id), Some(init)) = (node.get("id"), node.get("init")) {
                    self.visit_alias(react, id, init.unwrap_as());
                }
            }
            Kind::MemberExpression => {
                let (Some(object), Some(property)) = (node.get("object"), node.get("property"))
                else {
                    return false;
                };
                if self.is_state(react, object.unwrap_as()) {
                    // `this.state[a]` can read every field
                    if node.is_true("computed") && !property.is(Kind::Literal) {
                        return true;
                    }
                    self.add_used(property);
                    return false;
                }
                return node.parent().is_some_and(|parent| parent.is(Kind::CallExpression))
                    && self.is_state(react, node);
            }
            Kind::JSXSpreadAttribute | Kind::SpreadElement => {
                return node.get("argument").is_some_and(|spread| self.is_state(react, spread));
            }
            _ => {}
        }
        false
    }

    /// Functions of a `createReactClass` component.
    fn visit_function(&mut self, react: React, function: Node<'c, 'a>) {
        let Some(parent) = function.parent() else { return };
        if !parent.parent().is_some_and(|owner| react.is_es5_component(owner)) {
            return;
        }
        if parent.get("key").and_then(Node::name) != Some("getInitialState") {
            self.aliases = Some(FxHashSet::default());
            return;
        }
        let last = function.get("body").and_then(|body| body.nodes("body").next_back());
        let returned = last.filter(|last| last.is(Kind::ReturnStatement));
        self.add_fields(returned.and_then(|last| last.get("argument")));
    }

    /// `this.state = { a: 1 }` in the constructor, or an assignment of the state itself.
    fn visit_assignment(&mut self, react: React, left: Node<'c, 'a>, right: Node<'c, 'a>) {
        let is_state = left.is(Kind::MemberExpression)
            && left.get("object").is_some_and(is_this)
            && left.get("property").and_then(Node::static_name).as_deref() == Some("state");
        if !(is_state && right.is(Kind::ObjectExpression)) {
            self.visit_alias(react, left, right);
            return;
        }
        let function = right.ancestors().find(|node| node.is(Kind::FunctionExpression));
        let is_in_constructor = function.and_then(Node::parent).is_some_and(|method| {
            method.is(Kind::MethodDefinition) && method.string("kind") == Some("constructor")
        });
        if is_in_constructor {
            self.add_fields(Some(right));
        }
    }

    fn exit_member(&mut self, member: Node) {
        let is_arrow_function =
            member.get("value").is_some_and(|value| value.is(Kind::ArrowFunctionExpression));
        if member.is(Kind::MethodDefinition) || (!member.is_true("static") && is_arrow_function) {
            self.aliases = None;
        }
    }

    fn report_unused(self, ctx: &LintContext) {
        for field in self.fields {
            let Some(name) = field.get("key").and_then(Node::static_name) else { continue };
            if !self.used.contains(&name) {
                ctx.diagnostic(
                    OxcDiagnostic::warn(format!("Unused state field: '{name}'"))
                        .with_label(field.span()),
                );
            }
        }
    }

    /// `addStateFields`, for a node that may be an object.
    fn add_fields(&mut self, object: Option<Node<'c, 'a>>) {
        let Some(object) = object.filter(|object| object.is(Kind::ObjectExpression)) else {
            return;
        };
        self.fields.extend(object.nodes("properties").filter(|property| {
            property.is(Kind::Property)
                && property.get("key").is_some_and(|key| {
                    key.static_name().is_some()
                        && !(key.is(Kind::Identifier) && property.is_true("computed"))
                })
        }));
    }

    fn add_used(&mut self, node: Node) {
        self.used.extend(node.static_name().filter(|name| !name.is_empty()));
    }

    fn add_alias(&mut self, name: Option<CompactStr>) {
        if let Some(aliases) = &mut self.aliases {
            aliases.extend(name);
        }
    }

    /// `this.setState({ a: 1 })` and `this.setState((state) => ({ a: 1 }))`.
    fn visit_call(&mut self, call: Node<'c, 'a>) {
        let is_set_state = call.get("callee").map(Node::unwrap_as).is_some_and(|callee| {
            callee.is(Kind::MemberExpression)
                && callee.get("object").is_some_and(is_this)
                && callee.get("property").and_then(Node::static_name).as_deref() == Some("setState")
        });
        let argument = call.nodes("arguments").next().map(Node::unwrap_as);
        let Some(argument) = argument.filter(|_| is_set_state) else { return };
        if !argument.is(Kind::ArrowFunctionExpression) {
            self.add_fields(Some(argument));
            return;
        }
        self.add_fields(argument.get("body").map(Node::unwrap_as));
        if let Some(state) = argument.nodes("params").next()
            && self.aliases.is_some()
        {
            if state.is(Kind::ObjectPattern) {
                self.visit_state_pattern(state);
            } else {
                self.add_alias(state.static_name());
            }
        }
    }

    /// `state = { a: 1 }` and other fields of the class.
    fn visit_field(&mut self, react: React<'c, 'a>, field: Node<'c, 'a>) {
        let name = field.get("key").and_then(Node::static_name);
        let Some(value) = field.get("value") else { return };
        if !field.is_true("static") {
            let value = value.unwrap_as();
            if name.as_deref() == Some("state") {
                self.add_fields(Some(value));
            }
            if value.is(Kind::ArrowFunctionExpression) {
                self.aliases = Some(FxHashSet::default());
            }
            return;
        }
        // `static getDerivedStateFromProps = (props, state) => state.a`
        if name.as_deref() != Some("getDerivedStateFromProps") {
            return;
        }
        let Some(state) = value.nodes("params").nth(1).and_then(Node::name) else { return };
        let Some(variable) = react.variable_of_function(value, state) else { return };
        for reference in react.references(variable) {
            if let Some(member) = reference.parent().filter(|it| it.is(Kind::MemberExpression))
                && let Some(property) = member.get("property")
            {
                self.add_used(property);
            }
        }
    }

    /// `handleAssignment`: `const { a } = this.state` and `const state = this.state`.
    fn visit_alias(&mut self, react: React, left: Node, right: Node) {
        if left.is(Kind::Identifier) {
            if self.is_state(react, right) {
                self.add_alias(left.static_name());
            }
            return;
        }
        if !left.is(Kind::ObjectPattern) {
            return;
        }
        if self.is_state(react, right) {
            self.visit_state_pattern(left);
            return;
        }
        if !is_this(right) || self.aliases.is_none() {
            return;
        }
        // `const { state } = this`
        for property in left.nodes("properties") {
            let key = property.get("key").and_then(Node::static_name);
            let Some(value) = property.get("value") else { continue };
            if key.as_deref() != Some("state") {
                continue;
            }
            if let Some(name) = value.static_name().filter(|name| !name.is_empty()) {
                self.add_alias(Some(name));
            } else if value.is(Kind::ObjectPattern) {
                self.visit_state_pattern(value);
            }
        }
    }

    /// `handleStateDestructuring`: all fields that a pattern takes out of the state.
    fn visit_state_pattern(&mut self, pattern: Node) {
        for property in pattern.nodes("properties") {
            if property.is(Kind::Property) {
                if let Some(key) = property.get("key") {
                    self.add_used(key);
                }
            } else if let Some(rest) = property.get("argument") {
                self.add_alias(rest.static_name());
            }
        }
    }

    /// `isStateReference`: whether a node can be `this.state`.
    fn is_state(&self, react: React, node: Node) -> bool {
        let is_direct = node.is(Kind::MemberExpression)
            && node.get("object").is_some_and(is_this)
            && node.property_name() == Some("state");
        let is_alias = || {
            node.is(Kind::Identifier)
                && self
                    .aliases
                    .as_ref()
                    .is_some_and(|aliases| node.name().is_some_and(|name| aliases.contains(name)))
        };
        is_direct || is_alias() || is_state_parameter(react, node)
    }
}

/// Whether a node is `this`, also with `this as any`.
fn is_this(node: Node) -> bool {
    node.unwrap_as().is(Kind::ThisExpression)
}

/// Whether the node names the state that a lifecycle method gets as its second parameter.
///
/// The original compares two missing names as equal. Any node without a name counts as the state
/// in a method whose second parameter is a pattern.
fn is_state_parameter(react: React, node: Node) -> bool {
    react.scopes_around(node).any(|scope| {
        let method = react
            .block(scope)
            .and_then(Node::parent)
            .filter(|method| method.is(Kind::MethodDefinition));
        let Some(method) = method else { return false };
        let gets_state = match method.get("key").and_then(Node::name) {
            Some("getDerivedStateFromProps") => method.is_true("static"),
            Some(
                "shouldComponentUpdate"
                | "componentWillUpdate"
                | "UNSAFE_componentWillUpdate"
                | "getSnapshotBeforeUpdate"
                | "componentDidUpdate",
            ) => true,
            _ => false,
        };
        gets_state
            && method
                .get("value")
                .filter(|value| value.is(Kind::FunctionExpression))
                .and_then(|value| value.nodes("params").nth(1))
                .is_some_and(|state| state.name() == node.name())
    })
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnusedState>();
}
