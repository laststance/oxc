use cow_utils::CowUtils;
use oxc_ast::{
    AstKind,
    ast::{JSXChild, JSXElement},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{
        source_code::is_whitespace,
        utils::{
            js_text::{js_trim, jsx_child_text},
            jsx_a11y::{Attributes, Value, element_type, is_hidden_from_screen_reader},
        },
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct AnchorAmbiguousText(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Config {
    /// The texts to report, in lower case.
    words: Option<Vec<String>>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows link texts such as "click here".
    ///
    /// ### Why is this bad?
    ///
    /// Screen reader users list the links of a page, where such a text says nothing.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <a>here</a>
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <a>The price list</a>
    /// ```
    AnchorAmbiguousText,
    jsx_a11y,
    restriction,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow ambiguous link texts.",
);

const DEFAULT_WORDS: [&str; 5] = ["click here", "here", "link", "a link", "learn more"];

impl Rule for AnchorAmbiguousText {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        if element_type(element, ctx).as_deref() != Some("a") {
            return;
        }
        let AstKind::JSXElement(parent) = ctx.nodes().parent_kind(node.id()) else { return };
        let words: Vec<&str> = match &self.0.words {
            Some(words) => words.iter().map(String::as_str).collect(),
            None => DEFAULT_WORDS.to_vec(),
        };
        if !words.contains(&accessible_text(parent, ctx).as_str()) {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn(format!(
                "Ambiguous text within anchor. Screen reader users rely on link text for context; the words \"{}\" are ambiguous and do not provide enough context.",
                words.join("\", \"")
            ))
            .with_label(element.span),
        );
    }
}

/// `standardizeSpaceAndCase`.
fn standardize(text: &str) -> String {
    let stripped: String = js_trim(text).chars().filter(|c| !",.?¿!‽¡;:".contains(*c)).collect();
    // `/\s\s+/g`, which leaves a single white space character as it is
    let mut result = String::with_capacity(stripped.len());
    let mut chars = stripped.chars().peekable();
    while let Some(c) = chars.next() {
        if is_whitespace(c) && chars.peek().is_some_and(|&next| is_whitespace(next)) {
            while chars.peek().is_some_and(|&next| is_whitespace(next)) {
                chars.next();
            }
            result.push(' ');
        } else {
            result.push(c);
        }
    }
    result.cow_to_lowercase().into_owned()
}

/// `getAccessibleChildText`: the text that a screen reader says for an element.
fn accessible_text<'a>(element: &JSXElement<'a>, ctx: &LintContext<'a>) -> String {
    let opening = &element.opening_element;
    let attributes = Attributes::new(&opening.attributes, ctx);
    // The original throws on a truthy value that is no string
    if let Value::String(label) = attributes.literal("aria-label")
        && !label.is_empty()
    {
        return standardize(&label);
    }
    let element_type = element_type(opening, ctx);
    if element_type.as_deref() == Some("img")
        && let Value::String(alt) = attributes.literal("alt")
        && !alt.is_empty()
    {
        return standardize(&alt);
    }
    if element_type
        .is_some_and(|name| is_hidden_from_screen_reader(&name, &opening.attributes, ctx))
    {
        return String::new();
    }
    let texts: Vec<String> = element
        .children
        .iter()
        .map(|child| match child {
            JSXChild::Text(text) => jsx_child_text(text, ctx).into_owned(),
            JSXChild::Element(child) => accessible_text(child, ctx),
            _ => String::new(),
        })
        .collect();
    standardize(&texts.join(" "))
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<AnchorAmbiguousText>();
}
