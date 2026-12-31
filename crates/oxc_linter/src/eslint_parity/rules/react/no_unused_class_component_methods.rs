use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_str::CompactStr;
use rustc_hash::FxHashSet;

use crate::{
    context::LintContext,
    eslint_parity::utils::react::{Kind, Node, Step},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUnusedClassComponentMethods;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows methods and properties of a class component that nothing uses.
    ///
    /// The rule only looks at uses through `this` in the same class.
    ///
    /// ### Why is this bad?
    ///
    /// Code that nothing calls still takes time to read and to keep up.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// class Foo extends React.Component {
    ///   handleClick() {}
    ///   render() {
    ///     return null;
    ///   }
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// class Foo extends React.Component {
    ///   handleClick() {}
    ///   render() {
    ///     return <button onClick={this.handleClick} />;
    ///   }
    /// }
    /// ```
    NoUnusedClassComponentMethods,
    react,
    correctness,
    version = "1.100.0",
    short_description = "Disallow unused methods and properties of class components.",
);

/// The component that the walk is in.
struct Component<'c, 'a> {
    node: Node<'c, 'a>,
    is_class: bool,
    /// Keys of all members, and names that a method assigns to `this`.
    properties: Vec<Node<'c, 'a>>,
    used: FxHashSet<CompactStr>,
    is_in_static_member: bool,
}

impl<'c, 'a> Component<'c, 'a> {
    fn new(node: Node<'c, 'a>, is_class: bool) -> Self {
        Self {
            node,
            is_class,
            properties: vec![],
            used: FxHashSet::default(),
            is_in_static_member: false,
        }
    }

    fn report_unused(self, ctx: &LintContext) {
        let class_name = self.node.get("id").and_then(Node::name).filter(|name| !name.is_empty());
        for property in self.properties {
            let Some(name) = property.static_name() else { continue };
            if self.used.contains(&name) || is_known_method(&name, self.is_class) {
                continue;
            }
            let message = match class_name {
                Some(class) => format!("Unused method or property \"{name}\" of class \"{class}\""),
                None => format!("Unused method or property \"{name}\""),
            };
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(property.span()));
        }
    }
}

impl Rule for NoUnusedClassComponentMethods {
    fn run_once(&self, ctx: &LintContext) {
        if !ctx.may_have_components() {
            return;
        }
        let react = ctx.react();
        if !react.has_class_component() {
            return;
        }
        // A class inside of another one replaces it for good, as in the original
        let mut current: Option<Component> = None;
        for step in react.steps() {
            match step {
                Step::Enter(node) => match node.kind() {
                    Kind::ClassDeclaration if react.is_es6_component(node) => {
                        current = Some(Component::new(node, true));
                    }
                    Kind::ObjectExpression if react.is_es5_component(node) => {
                        current = Some(Component::new(node, false));
                    }
                    _ => {
                        if let Some(class) = &mut current {
                            visit_member(class, node);
                        }
                    }
                },
                Step::Exit(node) => {
                    let is_end = match node.kind() {
                        Kind::ClassDeclaration => true,
                        Kind::ObjectExpression => {
                            current.as_ref().is_some_and(|class| class.node == node)
                        }
                        Kind::MethodDefinition | Kind::PropertyDefinition => {
                            if let Some(class) = &mut current {
                                class.is_in_static_member = false;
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

fn visit_member<'c, 'a>(class: &mut Component<'c, 'a>, node: Node<'c, 'a>) {
    let is_this = |field: &str| node.get(field).is_some_and(|node| node.is(Kind::ThisExpression));
    match node.kind() {
        Kind::Property if node.parent() == Some(class.node) => {
            class.properties.extend(static_key(node, "key"));
        }
        Kind::MethodDefinition | Kind::PropertyDefinition => {
            if node.is_true("static") {
                class.is_in_static_member = true;
            } else {
                class.properties.extend(static_key(node, "key"));
            }
        }
        Kind::MemberExpression if !class.is_in_static_member && is_this("object") => {
            let Some(property) = static_key(node, "property") else { return };
            if node.is_assignment_target() {
                class.properties.push(property);
            } else {
                class.used.extend(property.static_name());
            }
        }
        // `const { a } = this`
        Kind::VariableDeclarator if !class.is_in_static_member && is_this("init") => {
            let Some(id) = node.get("id").filter(|id| id.is(Kind::ObjectPattern)) else { return };
            let keys = id
                .nodes("properties")
                .filter(|property| property.is(Kind::Property))
                .filter_map(|property| static_key(property, "key")?.static_name());
            class.used.extend(keys);
        }
        _ => {}
    }
}

/// The key of a node, if its name is known without running the code.
fn static_key<'c, 'a>(node: Node<'c, 'a>, field: &str) -> Option<Node<'c, 'a>> {
    node.get(field).filter(|key| match key.kind() {
        Kind::Literal => true,
        Kind::TemplateLiteral => key.count("expressions") == 0,
        Kind::Identifier => !node.is_true("computed"),
        _ => false,
    })
}

/// Whether React uses this member, so that no code of the class has to.
fn is_known_method(name: &str, is_class: bool) -> bool {
    match name {
        "constructor"
        | "componentDidCatch"
        | "componentDidMount"
        | "componentDidUpdate"
        | "componentWillMount"
        | "componentWillReceiveProps"
        | "componentWillUnmount"
        | "componentWillUpdate"
        | "getChildContext"
        | "getSnapshotBeforeUpdate"
        | "render"
        | "shouldComponentUpdate"
        | "UNSAFE_componentWillMount"
        | "UNSAFE_componentWillReceiveProps"
        | "UNSAFE_componentWillUpdate" => true,
        "state" => is_class,
        "getInitialState" | "getDefaultProps" | "mixins" => !is_class,
        _ => false,
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnusedClassComponentMethods>();
}
