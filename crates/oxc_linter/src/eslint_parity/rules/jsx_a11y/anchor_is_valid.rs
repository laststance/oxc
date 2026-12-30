use oxc_ast::{AstKind, ast::JSXAttributeItem};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::jsx_a11y::{Attributes, Value, element_type},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct AnchorIsValid(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    /// Components to check like `a`.
    components: Vec<String>,
    /// Attributes that hold the address besides `href`.
    special_link: Vec<String>,
    /// Which of the three checks run, all by default.
    aspects: Option<Vec<Aspect>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
enum Aspect {
    NoHref,
    InvalidHref,
    PreferButton,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a link to lead somewhere, and asks for a button where it only runs code.
    ///
    /// ### Why is this bad?
    ///
    /// Keyboard and screen reader users expect a link to open a page.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <a href="#" onClick={open}>Open</a>
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <button onClick={open}>Open</button>
    /// ```
    AnchorIsValid,
    jsx_a11y,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Require valid links.",
);

const PREFER_BUTTON: &str = "Anchor used as a button. Anchors are primarily expected to navigate. Use the button element instead. Learn more: https://github.com/jsx-eslint/eslint-plugin-jsx-a11y/blob/HEAD/docs/rules/anchor-is-valid.md";
const NO_HREF: &str = "The href attribute is required for an anchor to be keyboard accessible. Provide a valid, navigable address as the href value. If you cannot provide an href, but still need the element to resemble a link, use a button and change it with appropriate styles. Learn more: https://github.com/jsx-eslint/eslint-plugin-jsx-a11y/blob/HEAD/docs/rules/anchor-is-valid.md";
const INVALID_HREF: &str = "The href attribute requires a valid value to be accessible. Provide a valid, navigable address as the href value. If you cannot provide a valid href, but still need the element to resemble a link, use a button and change it with appropriate styles. Learn more: https://github.com/jsx-eslint/eslint-plugin-jsx-a11y/blob/HEAD/docs/rules/anchor-is-valid.md";

impl Rule for AnchorIsValid {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        if !element_type(element, ctx)
            .is_some_and(|name| name == "a" || self.0.components.contains(&name))
        {
            return;
        }
        let is_active =
            |aspect| self.0.aspects.as_ref().is_none_or(|aspects| aspects.contains(&aspect));
        let attributes = Attributes::new(&element.attributes, ctx);
        let values: Vec<Value> = std::iter::once("href")
            .chain(self.0.special_link.iter().map(String::as_str))
            .map(|name| attributes.value(name))
            .filter(|value| !matches!(value, Value::Undefined | Value::Null))
            .collect();
        let report = |message: &'static str| {
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(element.span));
        };
        let has_click = attributes.get("onClick").is_some();
        if values.is_empty() {
            // A spread object can hold the address
            if element
                .attributes
                .iter()
                .any(|item| matches!(item, JSXAttributeItem::SpreadAttribute(_)))
            {
                return;
            }
            if is_active(Aspect::NoHref) && (!has_click || !is_active(Aspect::PreferButton)) {
                report(NO_HREF);
            }
            if has_click && is_active(Aspect::PreferButton) {
                report(PREFER_BUTTON);
            }
            return;
        }
        if !values.iter().any(is_invalid_href) {
            return;
        }
        if has_click && is_active(Aspect::PreferButton) {
            report(PREFER_BUTTON);
        } else if is_active(Aspect::InvalidHref) {
            report(INVALID_HREF);
        }
    }
}

/// An empty text, `#`, or `javascript:` behind characters that are no word characters.
fn is_invalid_href(value: &Value) -> bool {
    let Value::String(href) = value else { return false };
    href.is_empty()
        || href == "#"
        || href
            .trim_start_matches(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .starts_with("javascript:")
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<AnchorIsValid>();
}
