use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    context::LintContext,
    eslint_parity::utils::{react::is_object_method, react_prop_types::DefaultProps},
    rule::{DefaultRuleConfig, Rule},
};

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a prop type for each default value, and no default value for a required prop.
    ///
    /// The option `allowRequiredDefaults` allows default values for required props.
    ///
    /// ### Why is this bad?
    ///
    /// A default value without a prop type is often a typo or left over. For a required prop React never uses it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// MyComponent.propTypes = {
    ///   foo: PropTypes.string.isRequired,
    ///   bar: PropTypes.string,
    /// };
    /// MyComponent.defaultProps = { foo: "foo", baz: "baz" };
    ///
    /// function MyComponent({ foo, bar }) {
    ///   return <div>{foo}{bar}</div>;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// MyComponent.propTypes = {
    ///   foo: PropTypes.string.isRequired,
    ///   bar: PropTypes.string,
    /// };
    /// MyComponent.defaultProps = { bar: "bar" };
    ///
    /// function MyComponent({ foo, bar }) {
    ///   return <div>{foo}{bar}</div>;
    /// }
    /// ```
    DefaultPropsMatchPropTypes,
    react,
    correctness,
    config = DefaultPropsMatchPropTypes,
    version = "1.100.0",
    short_description = "Require a prop type that is not required for each default value.",
);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct DefaultPropsMatchPropTypes {
    /// Whether a required prop may have a default value.
    allow_required_defaults: bool,
}

impl Rule for DefaultPropsMatchPropTypes {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        DefaultRuleConfig::<Self>::from_value(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        if !ctx.may_have_components() {
            return;
        }
        let react = ctx.react();
        for component in react.components() {
            let Some(DefaultProps::Props(default_props)) = &component.default_props else {
                continue;
            };
            let Some(prop_types) =
                component.declared_prop_types.as_ref().filter(|types| !types.is_empty())
            else {
                continue;
            };
            for (name, node) in default_props {
                let message = match prop_types.get(name) {
                    Some(prop) if prop.is_required && !self.allow_required_defaults => {
                        format!("defaultProp \"{name}\" defined for isRequired propType.")
                    }
                    Some(_) => continue,
                    // `toString` and the like are in every object, so the original finds a type
                    None if is_object_method(name) => continue,
                    None => {
                        format!(
                            "defaultProp \"{name}\" has no corresponding propTypes declaration."
                        )
                    }
                };
                ctx.diagnostic(OxcDiagnostic::warn(message).with_label(react.node(*node).span()));
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<DefaultPropsMatchPropTypes>();
}
