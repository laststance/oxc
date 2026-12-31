use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use std::borrow::Cow;

use cow_utils::CowUtils;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        react::{INSTANCE_LIFECYCLE_METHODS, JsValue, Kind, Node, React, STATIC_LIFECYCLE_METHOD},
        react_presence::{imports_react, may_have_string},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoTypos;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Finds typos in the names of static properties, prop types and lifecycle methods.
    ///
    /// ### Why is this bad?
    ///
    /// React ignores a property such as `PropTypes` on a component, or a method such as `componentwillunmount`, without any message.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// class MyComponent extends React.Component {
    ///   static PropTypes = {};
    ///   componentwillunmount() {}
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// class MyComponent extends React.Component {
    ///   static propTypes = {};
    ///   componentWillUnmount() {}
    /// }
    /// ```
    NoTypos,
    react,
    suspicious,
    version = "1.100.0",
    short_description = "Find typos in the names of static properties and lifecycle methods.",
);

const STATIC_PROPERTIES: [&str; 4] =
    ["propTypes", "contextTypes", "childContextTypes", "defaultProps"];

/// Exports of the `prop-types` package.
const PROP_TYPES: [&str; 22] = [
    "array",
    "bigint",
    "bool",
    "func",
    "number",
    "object",
    "string",
    "symbol",
    "any",
    "arrayOf",
    "element",
    "elementType",
    "instanceOf",
    "node",
    "objectOf",
    "oneOf",
    "oneOfType",
    "shape",
    "exact",
    "checkPropTypes",
    "resetWarningCache",
    "PropTypes",
];

impl Rule for NoTypos {
    fn run_once(&self, ctx: &LintContext) {
        // It also reports an import without a name
        if !ctx.may_have_components() && !imports_react(ctx) && !may_have_string("prop-types", ctx)
        {
            return;
        }
        let react = ctx.react();
        let mut checker = Checker { react, prop_types_name: None, react_name: None };
        for node in react.nodes_of([
            Kind::ImportDeclaration,
            Kind::PropertyDefinition,
            Kind::MethodDefinition,
            Kind::MemberExpression,
            Kind::ObjectExpression,
        ]) {
            match node.kind() {
                Kind::ImportDeclaration => checker.visit_import(node),
                Kind::PropertyDefinition
                    if node.is_true("static") && checker.is_in_component(node) =>
                {
                    checker.check_property(node.get("key"), node.get("value"), true);
                }
                Kind::MethodDefinition if checker.is_in_component(node) => {
                    checker.check_method(node);
                }
                Kind::MemberExpression => checker.visit_member(node),
                Kind::ObjectExpression
                    if react.is_es5_component(node)
                        && react.component(node, node.enter()).is_some() =>
                {
                    let properties = node.nodes("properties");
                    for property in properties.filter(|it| !it.is(Kind::SpreadElement)) {
                        let value = property.get("value");
                        checker.check_property(property.get("key"), value, false);
                        checker.check_method(property);
                    }
                }
                _ => {}
            }
        }
    }
}

struct Checker<'c, 'a> {
    react: React<'c, 'a>,
    /// Name that the file gives to `PropTypes`.
    prop_types_name: Option<&'c str>,
    /// First name that the file imports from `react`.
    react_name: Option<&'c str>,
}

impl<'c, 'a> Checker<'c, 'a> {
    fn report(&self, node: Node, message: impl Into<Cow<'static, str>>) {
        self.react.context().diagnostic(OxcDiagnostic::warn(message).with_label(node.span()));
    }

    fn visit_import(&mut self, node: Node<'c, 'a>) {
        let Some(source) = node.get("source").map(Node::value) else { return };
        let first = node.nodes("specifiers").next();
        let local_name = |node: Node<'c, 'a>| node.get("local").and_then(Node::name);
        match (source.as_str(), first) {
            (Some("prop-types"), Some(first)) => self.prop_types_name = local_name(first),
            (Some("prop-types"), None) => {
                self.report(node, "`'prop-types'` imported without a local `PropTypes` binding.");
            }
            (Some("react"), Some(first)) => {
                self.react_name = local_name(first);
                let prop_types = node.nodes("specifiers").find(|specifier| {
                    specifier.get("imported").and_then(Node::name) == Some("PropTypes")
                });
                if let Some(prop_types) = prop_types {
                    self.prop_types_name = local_name(prop_types);
                }
            }
            (Some("react"), None) => {
                self.report(node, "`'react'` imported without a local `React` binding.");
            }
            _ => {}
        }
    }

    fn is_in_component(&self, member: Node) -> bool {
        let class = member.parent().and_then(Node::parent);
        class.is_some_and(|class| self.react.is_es6_component(class))
    }

    /// `A.propTypes = ...`.
    fn visit_member(&self, node: Node<'c, 'a>) {
        let is_static_property = node.property_name().is_some_and(|name| {
            STATIC_PROPERTIES.iter().any(|property| is_same_without_case(property, name))
        });
        if !is_static_property {
            return;
        }
        let assigned = node
            .parent()
            .filter(|parent| parent.is(Kind::AssignmentExpression))
            .and_then(|parent| parent.get("right"));
        let Some(assigned) = assigned else { return };
        let Some(component) = self.react.related_component(node) else { return };
        if self.react.is_es6_component(component)
            || (!component.is(Kind::ClassDeclaration) && self.react.is_returning_jsx(component))
        {
            self.check_property(node.get("property"), Some(assigned), true);
        }
    }

    /// `reportErrorIfPropertyCasingTypo`.
    fn check_property(&self, key: Option<Node>, value: Option<Node>, is_class: bool) {
        let Some(key) = key else { return };
        let Some(name) = key.name() else { return };
        if matches!(name, "propTypes" | "contextTypes" | "childContextTypes") {
            self.check_prop_types_object(value);
        }
        for property in STATIC_PROPERTIES {
            if name != property && is_same_without_case(property, name) {
                self.report(
                    key,
                    if is_class {
                        "Typo in static class property declaration"
                    } else {
                        "Typo in property declaration"
                    },
                );
            }
        }
    }

    /// `reportErrorIfLifecycleMethodCasingTypo`.
    fn check_method(&self, member: Node) {
        let Some(key) = member.get("key") else { return };
        let name = if key.is(Kind::Literal) { key.value() } else { JsValue::of(key.name()) };
        let Some(name) = name.as_str() else { return };
        if !member.is_true("static") && is_same_without_case(STATIC_LIFECYCLE_METHOD, name) {
            self.report(member, format!("Lifecycle method should be static: {name}"));
        }
        for method in INSTANCE_LIFECYCLE_METHODS.into_iter().chain([STATIC_LIFECYCLE_METHOD]) {
            if name != method && is_same_without_case(method, name) {
                self.report(
                    member,
                    format!(
                        "Typo in component lifecycle method declaration: {name} should be {method}"
                    ),
                );
            }
        }
    }

    fn check_prop_types_object(&self, node: Option<Node>) {
        if let Some(object) = node.filter(|node| node.is(Kind::ObjectExpression)) {
            for property in object.nodes("properties") {
                self.check_prop_type(property.get("value"));
            }
        }
    }

    /// `checkValidProp`: a value such as `PropTypes.shape({ a: ... }).isRequired`.
    fn check_prop_type(&self, node: Option<Node>) {
        if self.prop_types_name.is_none() && self.react_name.is_none() {
            return;
        }
        let Some(node) = node else { return };
        if node.is(Kind::CallExpression) {
            self.check_call(node);
            return;
        }
        if !node.is(Kind::MemberExpression) {
            return;
        }
        let (Some(object), Some(property)) = (node.get("object"), node.get("property")) else {
            return;
        };
        let inner = object.get("object").filter(|_| object.is(Kind::MemberExpression));
        if inner.is_some_and(|inner| self.is_prop_types(inner)) {
            self.check_name(object.get("property"));
            self.check_qualifier(property);
        } else if self.is_prop_types(object) && property.name() != Some("isRequired") {
            self.check_name(Some(property));
        } else if object.is(Kind::CallExpression) {
            self.check_qualifier(property);
            self.check_call(object);
        }
    }

    fn check_call(&self, call: Node) {
        let callee = call.get("callee").filter(|callee| callee.is(Kind::MemberExpression));
        let argument = call.nodes("arguments").next();
        match callee.and_then(Node::property_name) {
            Some("shape") => self.check_prop_types_object(argument),
            Some("oneOfType") => {
                let types = argument.filter(|argument| argument.is(Kind::ArrayExpression));
                for element in types.into_iter().flat_map(|types| types.nodes("elements")) {
                    self.check_prop_type(Some(element));
                }
            }
            _ => {}
        }
    }

    fn check_qualifier(&self, property: Node) {
        if property.name() != Some("isRequired") {
            let name = property.name().unwrap_or("undefined");
            self.report(property, format!("Typo in prop type chain qualifier: {name}"));
        }
    }

    fn check_name(&self, property: Option<Node>) {
        if let Some(property) = property
            && let Some(name) = property.name()
            && !PROP_TYPES.contains(&name)
        {
            self.report(property, format!("Typo in declared prop type: {name}"));
        }
    }

    /// `isPropTypesPackage`: `PropTypes` or `React.PropTypes`.
    fn is_prop_types(&self, node: Node) -> bool {
        let is_same = |name: Option<&str>, known: Option<&str>| name.is_some() && name == known;
        match node.kind() {
            Kind::Identifier => is_same(node.name(), self.prop_types_name),
            Kind::MemberExpression => {
                node.property_name() == Some("PropTypes")
                    && is_same(node.object_name(), self.react_name)
            }
            _ => false,
        }
    }
}

/// Whether two names are the same if case does not matter.
fn is_same_without_case(one: &str, other: &str) -> bool {
    if one.is_ascii() && other.is_ascii() {
        return one.eq_ignore_ascii_case(other);
    }
    one.cow_to_lowercase() == other.cow_to_lowercase()
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoTypos>();
}
