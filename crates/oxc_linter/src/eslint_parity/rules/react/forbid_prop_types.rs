use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        react::{Kind, Node, React},
        react_prop_types::{is_prop_wrapper_function, is_required_prop_type},
    },
    rule::{DefaultRuleConfig, Rule},
};

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows prop types that say little about a prop.
    ///
    /// The option `forbid` lists the types. The default is `any`, `array` and `object`. The options `checkContextTypes` and `checkChildContextTypes` also look at the types of the context.
    ///
    /// ### Why is this bad?
    ///
    /// `any`, `array` and `object` accept almost every value. `arrayOf` and `shape` tell a reader and React what the component expects.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function Component(props) {
    ///   return <div>{props.items}</div>;
    /// }
    /// Component.propTypes = { items: PropTypes.array };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function Component(props) {
    ///   return <div>{props.items}</div>;
    /// }
    /// Component.propTypes = { items: PropTypes.arrayOf(PropTypes.string) };
    /// ```
    ForbidPropTypes,
    react,
    restriction,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow prop types that say little about a prop.",
);

#[derive(Debug, Default, Clone, Deserialize)]
pub struct ForbidPropTypes(Box<Config>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    /// Names of the types that no prop may have.
    forbid: Vec<String>,
    /// Whether to check `contextTypes` too.
    check_context_types: bool,
    /// Whether to check `childContextTypes` too.
    check_child_context_types: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            forbid: ["any", "array", "object"].map(ToString::to_string).to_vec(),
            check_context_types: false,
            check_child_context_types: false,
        }
    }
}

impl Rule for ForbidPropTypes {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        DefaultRuleConfig::<Self>::from_value(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        let react = ctx.react();
        let mut checker = Checker {
            react,
            config: &self.0,
            prop_types_name: None,
            react_name: None,
            is_foreign: false,
        };
        for node in react.nodes_of([
            Kind::ImportDeclaration,
            Kind::PropertyDefinition,
            Kind::MemberExpression,
            Kind::MethodDefinition,
            Kind::CallExpression,
            Kind::ObjectExpression,
        ]) {
            match node.kind() {
                Kind::ImportDeclaration => checker.visit_import(node),
                Kind::PropertyDefinition if checker.is_checked(node) => {
                    checker.check_value(node.get("value"));
                }
                Kind::MemberExpression if checker.is_checked(node) => {
                    checker.check_value(node.parent().and_then(|parent| parent.get("right")));
                }
                Kind::MethodDefinition if checker.is_checked(node) => {
                    let returned = node.find_return_statement();
                    checker.check_value(returned.and_then(|node| node.get("argument")));
                }
                Kind::CallExpression => checker.visit_call(node),
                Kind::ObjectExpression => {
                    for property in node.nodes("properties") {
                        let object =
                            property.get("value").filter(|it| it.is(Kind::ObjectExpression));
                        if let Some(object) = object
                            && checker.is_checked(property)
                        {
                            checker.check_properties(object);
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

struct Checker<'c, 'a, 'o> {
    react: React<'c, 'a>,
    config: &'o Config,
    /// Name that the file gives to `PropTypes`.
    prop_types_name: Option<&'c str>,
    /// First name that the file imports from `react`.
    react_name: Option<&'c str>,
    /// Whether `PropTypes` comes from another package.
    is_foreign: bool,
}

impl<'c, 'a> Checker<'c, 'a, '_> {
    fn visit_import(&mut self, node: Node<'c, 'a>) {
        let source = node.get("source").map(Node::value);
        let local_name = |node: Node<'c, 'a>| node.get("local").and_then(Node::name);
        let first = node.nodes("specifiers").next().and_then(local_name);
        match source.as_ref().and_then(|source| source.as_str()) {
            Some("prop-types") => self.prop_types_name = first.or(self.prop_types_name),
            Some("react") => {
                self.react_name = first.or(self.react_name);
                let prop_types = node.nodes("specifiers").find(|specifier| {
                    specifier.get("imported").and_then(Node::name) == Some("PropTypes")
                });
                self.prop_types_name = prop_types.and_then(local_name).or(self.prop_types_name);
            }
            _ => {
                self.is_foreign |=
                    node.nodes("specifiers").any(|it| local_name(it) == Some("PropTypes"));
            }
        }
    }

    /// `isPropTypesPackage`. Without a foreign `PropTypes`, it takes every name for the package.
    fn is_prop_types_package(&self, node: Node) -> bool {
        let is_same = |name: Option<&str>, known: Option<&str>| name.is_some() && name == known;
        match node.kind() {
            Kind::Identifier => !self.is_foreign || is_same(node.name(), self.prop_types_name),
            Kind::MemberExpression => {
                !self.is_foreign || is_same(node.object_name(), self.react_name)
            }
            _ => false,
        }
    }

    /// Whether the value of a declaration or an assignment holds prop types.
    fn is_checked(&self, node: Node) -> bool {
        node.is_prop_types_declaration()
            || self.is_prop_types_package(node)
            || (self.config.check_context_types && node.is_context_types_declaration())
            || (self.config.check_child_context_types
                && node.key_name() == Some("childContextTypes"))
    }

    /// `PropTypes.shape({ ... })` anywhere in the code.
    fn visit_call(&self, node: Node<'c, 'a>) {
        let Some(callee) = node.get("callee") else { return };
        if callee.is(Kind::MemberExpression)
            && !callee.get("object").is_some_and(|object| self.is_prop_types_package(object))
            && !callee.is_prop_types_declaration()
        {
            return;
        }
        let is_shape = callee.name() == Some("shape") || callee.key_name() == Some("shape");
        if let Some(shape) = node.nodes("arguments").next().filter(|_| is_shape) {
            self.check_properties(shape);
        }
    }

    /// `checkNode`.
    fn check_value(&self, node: Option<Node<'c, 'a>>) {
        let mut node = node;
        while let Some(call) = node.filter(|node| node.is(Kind::CallExpression)) {
            let callee = call.get("callee").map(Node::text);
            if !is_prop_wrapper_function(self.react, callee) {
                return;
            }
            node = call.nodes("arguments").next();
        }
        let Some(node) = node else { return };
        if node.is(Kind::ObjectExpression) {
            self.check_properties(node);
        } else if node.is(Kind::Identifier) {
            let value = node.name().and_then(|name| self.react.variable_value(node, name));
            if let Some(value) = value {
                self.check_properties(value);
            }
        }
    }

    fn check_properties(&self, object: Node<'c, 'a>) {
        for property in object.nodes("properties").filter(|it| it.is(Kind::Property)) {
            let Some(mut value) = property.get("value") else { continue };
            if is_required_prop_type(value) {
                let Some(object) = value.get("object") else { continue };
                value = object;
            }
            if value.is(Kind::CallExpression) {
                let Some(callee) = value.get("callee") else { continue };
                if !self.is_prop_types_package(callee) {
                    continue;
                }
                for argument in value.nodes("arguments") {
                    let name = if argument.is(Kind::MemberExpression) {
                        argument.property_name()
                    } else {
                        argument.name()
                    };
                    self.report_if_forbidden(property, name);
                }
                value = callee;
            }
            if self.is_prop_types_package(value) {
                let name = if value.get("property").is_some() {
                    value.property_name()
                } else {
                    value.name()
                };
                self.report_if_forbidden(property, name);
            }
        }
    }

    fn report_if_forbidden(&self, property: Node, name: Option<&str>) {
        if let Some(name) = name
            && self.config.forbid.iter().any(|forbidden| forbidden == name)
        {
            self.react.context().diagnostic(
                OxcDiagnostic::warn(format!("Prop type \"{name}\" is forbidden"))
                    .with_label(property.span()),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ForbidPropTypes>();
}
