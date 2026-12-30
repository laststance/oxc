use cow_utils::CowUtils;
use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{
        source_code::is_whitespace,
        utils::jsx_a11y::{Attributes, Value, element_type},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct AutocompleteValid(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    /// Components to check like `input`.
    input_components: Vec<String>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a valid `autocomplete` value on inputs.
    ///
    /// ### Why is this bad?
    ///
    /// Browsers and assistive tools cannot fill in a field with a value that they do not know.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <input autocomplete="foo" />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <input autocomplete="name" />
    /// ```
    AutocompleteValid,
    jsx_a11y,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Require valid `autocomplete` values.",
);

/// The terms of `autocomplete-valid` in axe-core.
const STATE_TERMS: [&str; 11] = [
    "on",
    "off",
    "none",
    "false",
    "true",
    "disabled",
    "enabled",
    "undefined",
    "null",
    "xoff",
    "xon",
];
const STANDALONE_TERMS: [&str; 44] = [
    "name",
    "honorific-prefix",
    "given-name",
    "additional-name",
    "family-name",
    "honorific-suffix",
    "nickname",
    "username",
    "new-password",
    "current-password",
    "organization-title",
    "organization",
    "street-address",
    "address-line1",
    "address-line2",
    "address-line3",
    "address-level4",
    "address-level3",
    "address-level2",
    "address-level1",
    "country",
    "country-name",
    "postal-code",
    "cc-name",
    "cc-given-name",
    "cc-additional-name",
    "cc-family-name",
    "cc-number",
    "cc-exp",
    "cc-exp-month",
    "cc-exp-year",
    "cc-csc",
    "cc-type",
    "transaction-currency",
    "transaction-amount",
    "language",
    "bday",
    "bday-day",
    "bday-month",
    "bday-year",
    "sex",
    "url",
    "photo",
    "one-time-code",
];
const QUALIFIERS: [&str; 5] = ["home", "work", "mobile", "fax", "pager"];
const QUALIFIED_TERMS: [&str; 10] = [
    "tel",
    "tel-country-code",
    "tel-national",
    "tel-area-code",
    "tel-local",
    "tel-local-prefix",
    "tel-local-suffix",
    "tel-extension",
    "email",
    "impp",
];
const LOCATIONS: [&str; 2] = ["billing", "shipping"];
/// Values that axe-core asks a person to check, which the plugin does not report.
const IGNORED_VALUES: [&str; 5] = ["text", "pronouns", "gender", "message", "content"];

impl Rule for AutocompleteValid {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        let attributes = Attributes::new(&element.attributes, ctx);
        let Value::String(autocomplete) = attributes.literal("autocomplete") else { return };
        if !element_type(element, ctx)
            .is_some_and(|name| name == "input" || self.0.input_components.contains(&name))
        {
            return;
        }
        // axe-core does not check buttons and hidden fields, and throws on `type={1}`
        let input_type = match attributes.literal("type") {
            Value::String(text) => text.cow_to_lowercase().into_owned(),
            value if value.is_truthy() => return,
            _ => String::new(),
        };
        if matches!(input_type.as_str(), "submit" | "reset" | "button" | "hidden")
            || is_valid(&autocomplete)
        {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn("the autocomplete attribute is incorrectly formatted")
                .with_label(element.span),
        );
    }
}

/// `isValidAutocomplete` of axe-core, where an empty value is not checked at all.
fn is_valid(value: &str) -> bool {
    let value = value.cow_to_lowercase();
    let value = value.trim_matches(is_whitespace);
    if value.is_empty() || STATE_TERMS.contains(&value) {
        return true;
    }
    let mut terms: Vec<&str> = value.split(is_whitespace).filter(|term| !term.is_empty()).collect();
    if terms.last() == Some(&"webauthn") {
        terms.pop();
    }
    let mut terms = terms.as_slice();
    if terms.first().is_some_and(|term| term.len() > 8 && term.starts_with("section-")) {
        terms = &terms[1..];
    }
    if terms.first().is_some_and(|term| LOCATIONS.contains(term)) {
        terms = &terms[1..];
    }
    let mut is_qualified = false;
    if terms.first().is_some_and(|term| QUALIFIERS.contains(term)) {
        terms = &terms[1..];
        is_qualified = true;
    }
    let [purpose] = terms else { return false };
    IGNORED_VALUES.contains(purpose)
        || (!is_qualified && STANDALONE_TERMS.contains(purpose))
        || QUALIFIED_TERMS.contains(purpose)
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<AutocompleteValid>();
}
