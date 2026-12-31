use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        minimatch::{GlobOptions, Minimatch},
        react::{Kind, Node, React},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoUnstableNestedComponents(Box<Settings>);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows components that another component defines while it renders.
    ///
    /// A component in a prop whose name starts with `render` is fine. The option `propNamePattern` changes that pattern, and `allowAsProps` allows components in all props.
    ///
    /// ### Why is this bad?
    ///
    /// React sees a new component type on every render. It then removes the old DOM nodes with their state and builds them again.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function Component() {
    ///   function UnstableNestedComponent() {
    ///     return <div />;
    ///   }
    ///
    ///   return <UnstableNestedComponent />;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function OutsideDefinedComponent() {
    ///   return <div />;
    /// }
    ///
    /// function Component() {
    ///   return <OutsideDefinedComponent />;
    /// }
    /// ```
    NoUnstableNestedComponents,
    react,
    correctness,
    config = NoUnstableNestedComponentsConfig,
    version = "1.100.0",
    short_description = "Disallow components that are defined during a render.",
);

#[derive(Debug, Default, Clone)]
struct Settings {
    config: NoUnstableNestedComponentsConfig,
    /// `propNamePattern`, or `None` for the default.
    pattern: Option<Minimatch>,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct NoUnstableNestedComponentsConfig {
    /// The original accepts this option and does nothing with it.
    custom_validators: Vec<String>,
    /// Whether components may be in props.
    allow_as_props: bool,
    /// Glob for the names of props that may hold a component. The default is `render*`.
    prop_name_pattern: Option<String>,
}

impl Rule for NoUnstableNestedComponents {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        type Config = NoUnstableNestedComponentsConfig;
        let config = DefaultRuleConfig::<Config>::from_value(value)?.into_inner();
        let pattern = config.prop_name_pattern.as_deref().filter(|pattern| !pattern.is_empty());
        let pattern = pattern.map(|pattern| Minimatch::version_3(pattern, GlobOptions::default()));
        Ok(Self(Box::new(Settings { config, pattern })))
    }

    fn run_once(&self, ctx: &LintContext) {
        if !ctx.may_have_components() {
            return;
        }
        let react = ctx.react();
        for node in react.nodes_of([
            Kind::FunctionDeclaration,
            Kind::FunctionExpression,
            Kind::ArrowFunctionExpression,
            Kind::ClassDeclaration,
            Kind::CallExpression,
        ]) {
            let is_candidate = node.kind().is_function_like()
                || matches!(node.kind(), Kind::ClassDeclaration | Kind::CallExpression);
            if !is_candidate {
                continue;
            }
            let Some((parent_name, is_in_prop)) = self.unstable_parent(react, node) else {
                continue;
            };
            let parent = parent_name.map_or(" ".to_string(), |name| format!(" “{name}” "));
            let hint = if is_in_prop && !self.0.config.allow_as_props {
                " If you want to allow component creation in props, set allowAsProps option to true."
            } else {
                ""
            };
            ctx.diagnostic(
                OxcDiagnostic::warn(format!("Do not define components during render. React will see a new component type on every render and destroy the entire subtree’s DOM nodes and state (https://reactjs.org/docs/reconciliation.html#elements-of-different-types). Instead, move this component definition out of the parent component{parent}and pass data as props.{hint}"))
                    .with_label(node.span()),
            );
        }
    }
}

impl NoUnstableNestedComponents {
    /// Finds the component that defines this one while it renders.
    ///
    /// @returns The name of that component, and whether the nested one is in a prop.
    fn unstable_parent<'c>(
        &self,
        react: React<'c, '_>,
        node: Node<'c, '_>,
    ) -> Option<(Option<&'c str>, bool)> {
        let now = node.enter();
        let is_in_prop = is_component_in_prop(react, node);
        if react.component(node, now).is_none()
            && !is_in_prop
            && !is_function_in_class_component(react, node)
        {
            return None;
        }
        let parent = node.parent()?;
        let is_map_call = |node: Node| {
            node.get("callee").is_some_and(|callee| callee.property_name() == Some("map"))
        };
        let is_allowed_prop =
            is_in_prop && (self.0.config.allow_as_props || self.is_in_render_prop(node, parent));
        // A function that returns `null` only looks like a component
        let is_without_jsx = || {
            react
                .stateless_component(node, now)
                .is_some_and(|component| !react.is_returning_jsx(component))
        };
        if is_allowed_prop
            || is_map_call(node)
            || is_map_call(parent)
            || is_returned_from_hook(node)
            || self.is_direct_render_property(parent)
            || is_render_method(react, node, parent)
            || is_without_jsx()
        {
            return None;
        }
        let component = ancestors_in_program(node)
            .find(|ancestor| react.component(*ancestor, now).is_some())?;
        let own_name = component.get("id").and_then(Node::name);
        let name = own_name.or_else(|| {
            let parent = component.parent().filter(|_| component.is(Kind::ArrowFunctionExpression));
            parent?.get("id")?.name()
        });
        // React calls no function with a small first letter
        let is_small = name
            .and_then(|name| name.chars().next())
            .is_some_and(|first| first.len_utf16() == 2 || first.to_lowercase().eq([first]));
        (!is_small).then_some((name, is_in_prop))
    }

    fn matches_pattern(&self, name: Option<&str>) -> bool {
        name.is_some_and(|name| match &self.0.pattern {
            Some(pattern) => pattern.matches(name),
            // The default is `render*`
            None => name.starts_with("render"),
        })
    }

    /// `isDirectValueOfRenderProperty`: `{ renderFooter: () => <div /> }`.
    fn is_direct_render_property(&self, parent: Node) -> bool {
        parent.is(Kind::Property)
            && parent
                .get("key")
                .is_some_and(|key| key.is(Kind::Identifier) && self.matches_pattern(key.name()))
    }

    /// `isComponentInRenderProp`.
    fn is_in_render_prop(&self, node: Node, parent: Node) -> bool {
        if parent.is(Kind::Property) && self.matches_pattern(parent.get("key").and_then(Node::name))
        {
            return true;
        }
        // `<Component>{() => <div />}</Component>`
        if parent.is(Kind::JSXExpressionContainer)
            && parent.parent().is_some_and(|owner| owner.is(Kind::JSXElement))
        {
            return true;
        }
        let container =
            ancestors_in_program(node).find(|node| node.is(Kind::JSXExpressionContainer));
        let name = container
            .and_then(Node::parent)
            .filter(|owner| owner.is(Kind::JSXAttribute))
            .and_then(|attribute| attribute.get("name"))
            .filter(|name| name.is(Kind::JSXIdentifier))
            .and_then(Node::name);
        name == Some("children") || self.matches_pattern(name)
    }
}

/// The nodes around a node, without the program.
fn ancestors_in_program<'c, 'a>(node: Node<'c, 'a>) -> impl Iterator<Item = Node<'c, 'a>> {
    node.ancestors().take_while(|node| !node.is(Kind::Program))
}

/// `isComponentInProp`: a prop of JSX or of `createElement`, or any property of an object.
fn is_component_in_prop(react: React, node: Node) -> bool {
    if node.parent().is_some_and(|parent| parent.is(Kind::Property)) {
        return react.is_returning_jsx(node);
    }
    let is_in_attribute = ancestors_in_program(node).any(|ancestor| {
        // Only a JSX attribute has such a value
        ancestor.get("value").is_some_and(|value| value.is(Kind::JSXExpressionContainer))
    });
    if is_in_attribute {
        return react.is_returning_jsx(node);
    }
    if react.component(node, node.enter()).is_none() {
        return false;
    }
    let call = ancestors_in_program(node)
        .find(|node| node.is(Kind::CallExpression) && react.is_create_element(*node));
    call.is_some_and(|call| {
        // Also true if there is neither a second argument nor an object
        let object = ancestors_in_program(node).find(|node| node.is(Kind::ObjectExpression));
        call.nodes("arguments").nth(1) == object
    })
}

/// `isFunctionComponentInsideClassComponent`.
fn is_function_in_class_component(react: React, node: Node) -> bool {
    let now = node.enter();
    react.parent_component(node, now).is_some_and(|parent| parent.is(Kind::ClassDeclaration))
        && react
            .parent_stateless_component(node, now)
            .is_some_and(|parent| react.stateless_component(parent, now).is_some())
        && react.is_returning_jsx(node)
}

/// `isReturnStatementOfHook`: `useEffect(() => { return () => null })`.
fn is_returned_from_hook(node: Node) -> bool {
    if !node.parent().is_some_and(|parent| parent.is(Kind::ReturnStatement)) {
        return false;
    }
    let call = ancestors_in_program(node).find(|node| node.is(Kind::CallExpression));
    call.and_then(|call| call.get("callee")?.name()).is_some_and(|name| {
        name.strip_prefix("use").is_some_and(|rest| {
            rest.starts_with(|it: char| it.is_ascii_uppercase() || it.is_ascii_digit())
        })
    })
}

/// `isInsideRenderMethod`: the `render` of a class component, which the class itself stands for.
fn is_render_method(react: React, node: Node, parent: Node) -> bool {
    parent.is(Kind::MethodDefinition)
        && parent.get("key").and_then(Node::name) == Some("render")
        && react
            .parent_component(node, node.enter())
            .is_some_and(|component| component.is(Kind::ClassDeclaration))
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnstableNestedComponents>();
}
