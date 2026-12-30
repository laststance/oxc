use oxc_ast::{
    AstKind,
    ast::{JSXElement, JSXOpeningElement},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use schemars::JsonSchema;
use serde::Deserialize;
use smallvec::SmallVec;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::jsx_a11y::{
        Attributes, Prop, Value, element_type, has_accessible_child, is_presentation_role,
        prop_value,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct AltText(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Config {
    /// The kinds of elements to check, all four by default.
    elements: Option<Vec<String>>,
    /// Components to check like `img`.
    img: Vec<String>,
    /// Components to check like `object`.
    object: Vec<String>,
    /// Components to check like `area`.
    area: Vec<String>,
    /// Components to check like `input type="image"`.
    #[serde(rename = "input[type=\"image\"]")]
    input_image: Vec<String>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a text alternative for images, objects, image map areas and image buttons.
    ///
    /// ### Why is this bad?
    ///
    /// A screen reader has nothing to say for them without it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <img src="a.png" />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <img src="a.png" alt="A dog" />
    /// ```
    AltText,
    jsx_a11y,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Require alternative text.",
);

const DEFAULT_ELEMENTS: [&str; 4] = ["img", "object", "area", INPUT_IMAGE];
const INPUT_IMAGE: &str = "input[type=\"image\"]";

impl Rule for AltText {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        let Some(element_type) = element_type(element, ctx) else { return };
        let Some(kind) = self.kind_of(&element_type) else { return };
        let message = match kind {
            "img" => check_image(element, &element_type, ctx),
            "object" => {
                let AstKind::JSXElement(parent) = ctx.nodes().parent_kind(node.id()) else {
                    return;
                };
                check_object(element, parent, ctx)
            }
            "area" => check_area(element, ctx),
            _ => check_input(element, &element_type, ctx),
        };
        if let Some(message) = message {
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(element.span));
        }
    }
}

impl AltText {
    /// Which of the four checks an element gets, if any.
    fn kind_of(&self, element_type: &str) -> Option<&str> {
        // Asked for every element of a file, so the four defaults stay off the heap
        let listed: SmallVec<&str, 4> = match &self.0.elements {
            Some(elements) => elements.iter().map(String::as_str).collect(),
            None => DEFAULT_ELEMENTS.into_iter().collect(),
        };
        let components = |kind: &str| match kind {
            "img" => &self.0.img[..],
            "object" => &self.0.object[..],
            "area" => &self.0.area[..],
            INPUT_IMAGE => &self.0.input_image[..],
            _ => &[],
        };
        // `input` stands for `input[type="image"]`
        let as_listed = if element_type == "input" { INPUT_IMAGE } else { element_type };
        let is_checked = listed.iter().any(|&kind| {
            (if kind == INPUT_IMAGE { "input" } else { kind }) == element_type
                || components(kind).iter().any(|component| component == element_type)
        });
        if !is_checked {
            return None;
        }
        let kind = listed.iter().find(|&&kind| kind == as_listed).or_else(|| {
            listed.iter().find(|&&kind| components(kind).iter().any(|name| name == element_type))
        })?;
        // The original throws on a kind that it has no check for
        DEFAULT_ELEMENTS.into_iter().find(|known| known == kind)
    }
}

/// `ariaLabelHasValue`: any value but `undefined` and the empty text.
fn has_value(prop: Option<Prop<'_, '_>>, ctx: &LintContext<'_>) -> bool {
    match prop.map_or(Value::Undefined, |prop| prop_value(&prop, ctx)) {
        Value::Undefined => false,
        Value::String(text) => !text.is_empty(),
        _ => true,
    }
}

/// Whether the `alt` attribute is there with a value that says something, or is `alt=""`.
fn is_good_alt(prop: &Prop<'_, '_>, ctx: &LintContext<'_>) -> bool {
    let value = prop_value(prop, ctx);
    let has_no_value = matches!(prop, Prop::Attribute(attribute) if attribute.value.is_none());
    (value.is_truthy() && !has_no_value) || value == Value::String(String::new())
}

fn check_image<'a>(
    element: &JSXOpeningElement<'a>,
    element_type: &str,
    ctx: &LintContext<'a>,
) -> Option<String> {
    let attributes = Attributes::new(&element.attributes, ctx);
    let Some(alt) = attributes.get("alt") else {
        if is_presentation_role(attributes) {
            return Some("Prefer alt=\"\" over a presentational role. First rule of aria is to not use aria if it can be achieved via native HTML.".to_string());
        }
        // These are fine instead of `alt`, though `alt` is better
        for name in ["aria-label", "aria-labelledby"] {
            if let Some(prop) = attributes.get(name) {
                return (!has_value(Some(prop), ctx)).then(|| {
                    format!("The {name} attribute must have a value. The alt attribute is preferred over {name} for images.")
                });
            }
        }
        return Some(format!(
            "{element_type} elements must have an alt prop, either with meaningful text, or an empty string for decorative images."
        ));
    };
    (!is_good_alt(&alt, ctx)).then(|| {
        format!("Invalid alt value for {element_type}. Use alt=\"\" for presentational images.")
    })
}

fn has_label(attributes: Attributes<'_, '_>, ctx: &LintContext<'_>) -> bool {
    has_value(attributes.get("aria-label"), ctx)
        || has_value(attributes.get("aria-labelledby"), ctx)
}

fn check_object<'a>(
    element: &JSXOpeningElement<'a>,
    parent: &JSXElement<'a>,
    ctx: &LintContext<'a>,
) -> Option<String> {
    let attributes = Attributes::new(&element.attributes, ctx);
    let is_fine = has_label(attributes, ctx)
        || attributes.literal("title").is_truthy()
        || has_accessible_child(parent, ctx);
    (!is_fine).then(|| "Embedded <object> elements must have alternative text by providing inner text, aria-label or aria-labelledby props.".to_string())
}

fn check_area<'a>(element: &JSXOpeningElement<'a>, ctx: &LintContext<'a>) -> Option<String> {
    let attributes = Attributes::new(&element.attributes, ctx);
    let is_fine = has_label(attributes, ctx)
        || attributes.get("alt").is_some_and(|alt| is_good_alt(&alt, ctx));
    (!is_fine).then(|| "Each area of an image map must have a text alternative through the `alt`, `aria-label`, or `aria-labelledby` prop.".to_string())
}

fn check_input<'a>(
    element: &JSXOpeningElement<'a>,
    element_type: &str,
    ctx: &LintContext<'a>,
) -> Option<String> {
    let attributes = Attributes::new(&element.attributes, ctx);
    // A component is checked whatever its type is
    if element_type == "input" && attributes.value("type") != Value::String("image".to_string()) {
        return None;
    }
    let is_fine = has_label(attributes, ctx)
        || attributes.get("alt").is_some_and(|alt| is_good_alt(&alt, ctx));
    (!is_fine).then(|| "<input> elements with type=\"image\" must have a text alternative through the `alt`, `aria-label`, or `aria-labelledby` prop.".to_string())
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<AltText>();
}
