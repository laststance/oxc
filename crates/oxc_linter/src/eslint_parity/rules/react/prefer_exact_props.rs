use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        react::{Kind, Node, PropWrapper},
        react_prop_types::{exact_prop_wrappers, is_exact_prop_wrapper_function},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct PreferExactProps;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a function such as `exact` around `propTypes`.
    ///
    /// The setting `propWrapperFunctions` lists these functions with `exact: true`. Without that setting, the rule does nothing.
    ///
    /// ### Why is this bad?
    ///
    /// React says nothing about a prop that `propTypes` does not list. An exact wrapper reports it, so a typo in a prop name shows up.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// // settings: { "propWrapperFunctions": [{ "property": "exact", "exact": true }] }
    /// class Foo extends React.Component {
    ///   render() {
    ///     return <p>{this.props.bar}</p>;
    ///   }
    /// }
    /// Foo.propTypes = { bar: PropTypes.string };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// // settings: { "propWrapperFunctions": [{ "property": "exact", "exact": true }] }
    /// class Foo extends React.Component {
    ///   render() {
    ///     return <p>{this.props.bar}</p>;
    ///   }
    /// }
    /// Foo.propTypes = exact({ bar: PropTypes.string });
    /// ```
    PreferExactProps,
    react,
    restriction,
    version = "1.100.0",
    short_description = "Require a function such as `exact` around `propTypes`.",
);

impl Rule for PreferExactProps {
    fn run_once(&self, ctx: &LintContext) {
        let react = ctx.react();
        let wrappers: Vec<&PropWrapper> = exact_prop_wrappers(react).collect();
        if wrappers.is_empty() {
            return;
        }
        let names: Vec<String> = wrappers
            .iter()
            .map(|wrapper| match (&wrapper.object, &wrapper.property) {
                (Some(object), Some(property)) => format!("'{object}.{property}'"),
                (None, Some(property)) => format!("'{property}'"),
                // The original prints the setting itself here
                _ => "'[object Object]'".to_string(),
            })
            .collect();
        let one_of = if names.len() > 1 { "one of " } else { "" };
        let message =
            format!("Component propTypes should be exact by using {one_of}{}.", names.join(", "));
        let is_not_exact = |node: Node| match node.kind() {
            Kind::ObjectExpression => node.count("properties") > 0,
            Kind::CallExpression => !node
                .get("callee")
                .is_some_and(|callee| is_exact_prop_wrapper_function(react, callee.text())),
            _ => false,
        };
        for node in react.nodes().filter(|node| {
            matches!(node.kind(), Kind::PropertyDefinition | Kind::MemberExpression)
                && node.is_prop_types_declaration()
        }) {
            let is_field = node.is(Kind::PropertyDefinition);
            let value = if is_field {
                node.get("value")
            } else {
                node.parent().and_then(|parent| parent.get("right"))
            };
            let value = match value {
                Some(value) if value.is(Kind::Identifier) && !is_field => {
                    value.name().and_then(|name| react.variable_value(node, name))
                }
                value => value,
            };
            if value.is_some_and(is_not_exact) {
                ctx.diagnostic(OxcDiagnostic::warn(message.clone()).with_label(node.span()));
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferExactProps>();
}
