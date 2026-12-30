use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{Expression, JSXChild, JSXElement, JSXElementName, JSXOpeningElement},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::jsx_a11y::{
        element_type, get_prop, has_prop, is_hidden_from_screen_reader, prop_value,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct LabelHasFor(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    /// Elements to check like `label`.
    components: Vec<String>,
    /// How a label has to point at its control. Both ways by default.
    required: Option<Required>,
    /// Accept any accessible child in place of `required`.
    allow_children: bool,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
enum Required {
    One(Control),
    Some { some: Vec<Control> },
    Every { every: Vec<Control> },
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Control {
    /// The control is inside the label.
    Nesting,
    /// The label names the control with `htmlFor`.
    Id,
}

impl Control {
    fn name(self) -> &'static str {
        match self {
            Self::Nesting => "nesting",
            Self::Id => "id",
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a `label` to be tied to a form control, by default both by `htmlFor` and by
    /// holding the control.
    ///
    /// ### Why is this bad?
    ///
    /// A screen reader cannot say what an unlabeled control is for.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <label>Name</label>;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <label htmlFor="name">
    ///   <input id="name" />
    /// </label>;
    /// ```
    LabelHasFor,
    jsx_a11y,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce that `label` elements have an associated control.",
);

impl Rule for LabelHasFor {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        let Some(element_type) = element_type(element, ctx) else { return };
        if element_type != "label" && !self.0.components.contains(&element_type) {
            return;
        }
        let AstKind::JSXElement(parent) = ctx.nodes().parent_kind(node.id()) else { return };
        let check = |control: Control| {
            if self.0.allow_children {
                return has_accessible_child(parent, ctx);
            }
            match control {
                Control::Nesting => holds_control(&parent.children),
                Control::Id => has_id(element, ctx),
            }
        };
        let names =
            |controls: &[Control]| controls.iter().map(|c| c.name()).collect::<Vec<_>>().join(", ");
        let default = Required::Every { every: vec![Control::Nesting, Control::Id] };
        let message = match self.0.required.as_ref().unwrap_or(&default) {
            Required::Some { some } => (!some.iter().any(|&control| check(control))).then(|| {
                format!(
                    "Form label must have ANY of the following types of associated control: {}",
                    names(some)
                )
            }),
            Required::Every { every } => {
                (!every.iter().all(|&control| check(control))).then(|| {
                    format!(
                        "Form label must have ALL of the following types of associated control: {}",
                        names(every)
                    )
                })
            }
            Required::One(control) => (!check(*control)).then(|| {
                format!(
                    "Form label must have the following type of associated control: {}",
                    control.name()
                )
            }),
        };
        if let Some(message) = message {
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(element.span));
        }
    }
}

/// `validateNesting`: an `input`, `textarea` or `select` somewhere inside.
fn holds_control(children: &[JSXChild<'_>]) -> bool {
    children.iter().any(|child| match child {
        JSXChild::Element(element) => {
            matches!(&element.opening_element.name, JSXElementName::Identifier(name)
                if matches!(name.name.as_str(), "input" | "textarea" | "select"))
                || holds_control(&element.children)
        }
        JSXChild::Fragment(fragment) => holds_control(&fragment.children),
        _ => false,
    })
}

/// `validateID`: the first attribute for `htmlFor` that is there has a truthy value.
fn has_id<'a>(element: &JSXOpeningElement<'a>, ctx: &LintContext<'a>) -> bool {
    let names = ctx
        .settings()
        .json
        .as_ref()
        .and_then(|json| json.get("jsx-a11y")?.get("attributes")?.get("for")?.as_array());
    let names: Vec<&str> = match names {
        Some(names) => names.iter().filter_map(serde_json::Value::as_str).collect(),
        None => vec!["htmlFor"],
    };
    names.iter().find(|name| has_prop(&element.attributes, name)).is_some_and(|name| {
        get_prop(&element.attributes, name).is_some_and(|prop| prop_value(&prop).is_truthy())
    })
}

/// `hasAccessibleChild`.
fn has_accessible_child<'a>(element: &JSXElement<'a>, ctx: &LintContext<'a>) -> bool {
    element.children.iter().any(|child| match child {
        JSXChild::Text(text) => !text.value.is_empty(),
        JSXChild::Element(child) => {
            let child = &child.opening_element;
            let element_type = element_type(child, ctx).unwrap_or_default();
            !is_hidden_from_screen_reader(&element_type, &child.attributes)
        }
        // `{}` counts, `{undefined}` does not
        JSXChild::ExpressionContainer(container) => !matches!(
            container.expression.as_expression().map(Expression::without_parentheses),
            Some(Expression::Identifier(identifier)) if identifier.name == "undefined"
        ),
        _ => false,
    }) || has_prop(&element.opening_element.attributes, "dangerouslySetInnerHTML")
        || has_prop(&element.opening_element.attributes, "children")
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<LabelHasFor>();
}
