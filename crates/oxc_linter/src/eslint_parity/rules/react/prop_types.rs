use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use std::cell::Ref;

use cow_utils::CowUtils;
use oxc_str::CompactStr;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        react::{Component, JsValue, Node, React, is_object_method, with_custom_validators},
        react_prop_types::{self, PropShape, PropType},
    },
    rule::{DefaultRuleConfig, Rule},
};

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a prop type for each prop that a component reads.
    ///
    /// The option `ignore` lists props to leave out, `customValidators` lists objects whose functions are no plain prop types, and `skipUndeclared` only checks components that declare some props.
    ///
    /// ### Why is this bad?
    ///
    /// Prop types show how to use a component, and React reports a value of the wrong type during development.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function Hello({ name }) {
    ///   return <div>Hello {name}</div>;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function Hello({ name }) {
    ///   return <div>Hello {name}</div>;
    /// }
    /// Hello.propTypes = { name: PropTypes.string.isRequired };
    /// ```
    PropTypes,
    react,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Require a prop type for each prop that a component reads.",
);

#[derive(Debug, Default, Clone, Deserialize)]
pub struct PropTypes(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Names of props that need no type.
    ignore: Vec<String>,
    /// Objects whose functions accept everything, so that nested props need no type.
    custom_validators: Vec<String>,
    /// Whether to leave out components without any declaration.
    skip_undeclared: bool,
}

impl Rule for PropTypes {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        DefaultRuleConfig::<Self>::from_value(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        with_custom_validators(ctx, &self.0.custom_validators, |react| {
            let components = react.components();
            for component in &components {
                if self.must_check(component)
                    && !self.has_checked_inner_component(react, component, &components)
                {
                    self.check(react, component);
                }
            }
        });
    }
}

impl PropTypes {
    /// `mustBeValidated`.
    fn must_check(&self, component: &Component) -> bool {
        component.has_used_prop_types()
            && !component.ignore_props_validation
            && !(self.0.skip_undeclared && component.declared_prop_types.is_none())
    }

    /// `checkNestedComponent`: whether this is `memo(forwardRef(...))`, where the inner component
    /// gets the reports.
    fn has_checked_inner_component(
        &self,
        react: React,
        component: &Component,
        components: &[Ref<Component>],
    ) -> bool {
        let node = react.node(component.node);
        let Some(inner) = node.nodes("arguments").next() else { return false };
        if callee_name(node) != Some("memo") || callee_name(inner) != Some("forwardRef") {
            return false;
        }
        components
            .iter()
            .find(|other| react.node(other.node).span().start == inner.span().start)
            .is_some_and(|inner| inner.ignore_props_validation || self.must_check(inner))
    }

    fn check(&self, react: React, component: &Component) {
        let node = react.node(component.node);
        for prop in component.used_prop_types() {
            let names: Vec<CompactStr> = prop.all_names.iter().map(JsValue::to_text).collect();
            let is_ignored =
                self.0.ignore.iter().any(|name| names.first().is_some_and(|it| **it == **name));
            if is_ignored || is_declared_around(react, node, &names) {
                continue;
            }
            let name = names.join(".");
            let name = name.cow_replace(".__COMPUTED_PROP__", "[]");
            react.context().diagnostic(
                OxcDiagnostic::warn(format!("'{name}' is missing in props validation"))
                    .with_label(react.node(prop.node).span()),
            );
        }
    }
}

/// Name of the function that a call names directly.
fn callee_name<'c>(node: Node<'c, '_>) -> Option<&'c str> {
    node.get("callee")?.name()
}

/// `isDeclaredInComponent`: whether the component or one around it declares the prop.
fn is_declared_around(react: React, node: Node, names: &[CompactStr]) -> bool {
    // Without a declaration, the original asks an empty object, which has `toString` too
    let nothing = react_prop_types::PropTypes::default();
    std::iter::once(node).chain(node.ancestors()).any(|node| {
        react.is_sure_component(node)
            && react.component_data(node).is_some_and(|component| {
                let declared = component.declared_prop_types.as_ref();
                is_declared(Some(declared.unwrap_or(&nothing)), names)
            })
    })
}

/// `internalIsDeclaredInComponent`.
///
/// @param `names` - `["a", "b"]` for `props.a.b`.
fn is_declared(prop_types: Option<&react_prop_types::PropTypes>, names: &[CompactStr]) -> bool {
    let mut prop_types = prop_types;
    for (index, name) in names.iter().enumerate() {
        let prop = prop_types.and_then(|known| {
            // `toString` and the like are in every object, before any key that fits all
            let prop = known.get(name);
            prop.or_else(|| known.get("__ANY_KEY__").filter(|_| !is_object_method(name)))
        });
        let Some(prop) = prop else {
            if is_object_method(name) && prop_types.is_some() {
                // A function has no nested types, but `__proto__` is an object without a type
                if name == "__proto__" {
                    return true;
                }
                prop_types = None;
                continue;
            }
            return name == "__COMPUTED_PROP__";
        };
        match &prop.shape {
            None => return true,
            Some(PropShape::Union(types)) => {
                let rest = &names[index + 1..];
                return rest.is_empty()
                    || types.iter().any(|types| is_declared_in_type(types, rest));
            }
            Some(_) => prop_types = prop.children(),
        }
    }
    true
}

/// Whether one type of a union has the nested prop.
fn is_declared_in_type(types: &PropType, names: &[CompactStr]) -> bool {
    match &types.shape {
        None => true,
        Some(PropShape::Union(types)) => {
            types.iter().any(|types| is_declared_in_type(types, names))
        }
        Some(_) => is_declared(types.children(), names),
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PropTypes>();
}
