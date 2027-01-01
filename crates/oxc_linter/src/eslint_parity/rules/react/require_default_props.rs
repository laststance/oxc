use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        react::{JsValue, Kind, Node, is_object_method},
        react_prop_types::{DefaultProps, PropTypes},
    },
    rule::{DefaultRuleConfig, Rule},
};

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a default value for each prop that is not required.
    ///
    /// The options `classes` and `functions` say how components give default values. `functions: "defaultArguments"` asks for them in the parameters. `forbidDefaultForRequired` reports default values of required props.
    ///
    /// ### Why is this bad?
    ///
    /// A component with a default value does not have to check for `undefined` in each place that uses the prop.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function MyComponent({ foo, bar }) {
    ///   return <div>{foo}{bar}</div>;
    /// }
    /// MyComponent.propTypes = {
    ///   foo: PropTypes.string.isRequired,
    ///   bar: PropTypes.string,
    /// };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function MyComponent({ foo, bar }) {
    ///   return <div>{foo}{bar}</div>;
    /// }
    /// MyComponent.propTypes = {
    ///   foo: PropTypes.string.isRequired,
    ///   bar: PropTypes.string,
    /// };
    /// MyComponent.defaultProps = { bar: "" };
    /// ```
    RequireDefaultProps,
    react,
    restriction,
    config = RequireDefaultProps,
    version = "1.100.0",
    short_description = "Require a default value for each prop that is not required.",
);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct RequireDefaultProps {
    /// Whether to report default values of required props.
    forbid_default_for_required: bool,
    /// How class components give default values.
    classes: ClassStyle,
    /// How function components give default values.
    functions: FunctionStyle,
    /// Whether to leave function components alone. The original deprecates it for `functions`.
    ignore_functional_components: bool,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
enum ClassStyle {
    #[default]
    DefaultProps,
    Ignore,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
enum FunctionStyle {
    DefaultArguments,
    #[default]
    DefaultProps,
    Ignore,
}

impl Rule for RequireDefaultProps {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        DefaultRuleConfig::<Self>::from_value(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        if !ctx.may_have_components() {
            return;
        }
        let react = ctx.react();
        let functions =
            if self.ignore_functional_components { FunctionStyle::Ignore } else { self.functions };
        for component in react.components() {
            let node = react.node(component.node);
            let is_function = node.kind().is_function_like();
            if (functions == FunctionStyle::Ignore && is_function)
                || (self.classes == ClassStyle::Ignore && node.kind().is_class())
            {
                continue;
            }
            let default_props = match &component.default_props {
                Some(DefaultProps::Unresolved) => continue,
                Some(DefaultProps::Props(props)) => Some(props),
                None => None,
            };
            let Some(prop_types) = &component.declared_prop_types else { continue };
            if functions == FunctionStyle::DefaultArguments && is_function {
                if default_props.is_some() {
                    report(ctx, node, "Don’t use defaultProps with function components.".into());
                }
                check_parameter(ctx, node, prop_types);
                continue;
            }
            for (name, prop) in prop_types {
                let Some(prop_node) = prop.node.map(|node| react.node(node)) else { continue };
                // `toString` and the like are in every object, so the original finds a default
                let has_default = is_object_method(name)
                    || default_props.is_some_and(|props| props.contains_key(name));
                if prop.is_required && has_default && self.forbid_default_for_required {
                    report(ctx, prop_node, needless_default(name));
                } else if !prop.is_required && !has_default {
                    report(
                        ctx,
                        prop_node,
                        format!(
                            "propType \"{name}\" is not required, but has no corresponding defaultProps declaration."
                        ),
                    );
                }
            }
        }
    }
}

/// `reportFunctionComponent`: default values in the parameters of a function component.
fn check_parameter(ctx: &LintContext, component: Node, prop_types: &PropTypes) {
    let Some(parameter) = component.nodes("params").next() else { return };
    if parameter.is(Kind::Identifier) {
        if prop_types.values().any(|prop| !prop.is_required) {
            report(
                ctx,
                parameter,
                "Must destructure props in the function signature to initialize an optional prop."
                    .into(),
            );
        }
        return;
    }
    if !parameter.is(Kind::ObjectPattern) {
        return;
    }
    for property in parameter.nodes("properties").filter(|it| it.is(Kind::Property)) {
        // The original calls all keys without a name `undefined`, here and in the prop types
        let name = &*JsValue::of(property.get("key").and_then(Node::name)).to_text();
        let declared = prop_types.get(name).map(|prop| prop.is_required);
        let inherited = || prop_types.is_inherited_required(name);
        let Some(is_required) =
            declared.or_else(inherited).or_else(|| is_object_method(name).then_some(false))
        else {
            continue;
        };
        let has_default =
            property.get("value").is_some_and(|value| value.is(Kind::AssignmentPattern));
        if is_required && has_default {
            report(ctx, property, needless_default(name));
        } else if !is_required && !has_default {
            report(
                ctx,
                property,
                format!(
                    "propType \"{name}\" is not required, but has no corresponding default argument value."
                ),
            );
        }
    }
}

fn needless_default(name: &str) -> String {
    format!("propType \"{name}\" is required and should not have a defaultProps declaration.")
}

fn report(ctx: &LintContext, node: Node, message: String) {
    ctx.diagnostic(OxcDiagnostic::warn(message).with_label(node.span()));
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<RequireDefaultProps>();
}
