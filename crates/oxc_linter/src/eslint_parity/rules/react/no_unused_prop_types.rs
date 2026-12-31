use std::rc::Rc;

use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        react::{Kind, React, with_custom_validators},
        react_prop_types::{PropShape, PropType, PropTypes, UsedProp},
    },
    rule::{DefaultRuleConfig, Rule},
};

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows prop types for props that the component never reads.
    ///
    /// The option `ignore` lists props to leave out, `customValidators` lists objects whose functions are no plain prop types, and `skipShapeProps: false` also checks the props in `PropTypes.shape`.
    ///
    /// ### Why is this bad?
    ///
    /// Such a prop type is left over from an old version, or the component forgot to use the prop.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// class Hello extends React.Component {
    ///   render() {
    ///     return <div>Hello</div>;
    ///   }
    /// }
    /// Hello.propTypes = { name: PropTypes.string };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// class Hello extends React.Component {
    ///   render() {
    ///     return <div>Hello {this.props.name}</div>;
    ///   }
    /// }
    /// Hello.propTypes = { name: PropTypes.string };
    /// ```
    NoUnusedPropTypes,
    react,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow prop types for props that the component never reads.",
);

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoUnusedPropTypes(Box<Config>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Names of props that nothing has to read.
    ignore: Vec<String>,
    /// Objects whose functions accept everything, so that the rule does not look into them.
    custom_validators: Vec<String>,
    /// Whether to leave out the props in `PropTypes.shape`.
    skip_shape_props: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { ignore: vec![], custom_validators: vec![], skip_shape_props: true }
    }
}

impl Rule for NoUnusedPropTypes {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        DefaultRuleConfig::<Self>::from_value(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        with_custom_validators(ctx, &self.0.custom_validators, |react| {
            for component in react.components() {
                if component.ignore_unused_prop_types_validation {
                    continue;
                }
                let used = component.used_prop_types();
                for prop in component.declared_prop_types.iter().flat_map(PropTypes::values) {
                    self.check(react, prop, &used);
                }
            }
        });
    }
}

impl NoUnusedPropTypes {
    /// `reportUnusedPropType`, for one prop and the props in it.
    fn check(&self, react: React, prop: &PropType, used: &[Rc<UsedProp>]) {
        let is_shape = matches!(prop.shape, Some(PropShape::Shape(_)));
        if is_shape && self.0.skip_shape_props {
            return;
        }
        let node = prop.node.map(|node| react.node(node));
        let types = node.and_then(|node| node.get("typeAnnotation")?.get("typeAnnotation"));
        // `a?: never` says that nobody may give the prop
        if types.is_some_and(|types| types.is(Kind::TSNeverKeyword)) {
            return;
        }
        let name = prop.full_name.to_text();
        if let Some(node) = node
            && !self.0.ignore.iter().any(|ignored| **ignored == *name)
            && !is_used(prop, is_shape, used)
        {
            let node = node.get("key").unwrap_or(node);
            react.context().diagnostic(
                OxcDiagnostic::warn(format!("'{name}' PropType is defined but prop is never used"))
                    .with_label(node.span()),
            );
        }
        match &prop.shape {
            Some(PropShape::Union(types)) => {
                for prop in types {
                    self.check(react, prop, used);
                }
            }
            _ => {
                for prop in prop.children().into_iter().flat_map(PropTypes::values) {
                    self.check(react, prop, used);
                }
            }
        }
    }
}

/// `isPropUsed`. One used prop is enough for a shape, whatever its name is.
fn is_used(prop: &PropType, is_shape: bool, used: &[Rc<UsedProp>]) -> bool {
    let is_any_key = prop.name.as_str() == Some("__ANY_KEY__");
    used.iter().any(|used| is_shape || is_any_key || used.name == prop.name)
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnusedPropTypes>();
}
