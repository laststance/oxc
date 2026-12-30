use cow_utils::CowUtils;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::JSXAttributeValue};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::js_text::jsx_attribute_text,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct JsxQuotes(Mode);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum Mode {
    /// Require double quotes, unless the value holds a double quote.
    #[default]
    PreferDouble,
    /// Require single quotes, unless the value holds a single quote.
    PreferSingle,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces one kind of quote around JSX attribute values.
    ///
    /// ### Why is this bad?
    ///
    /// JSX strings have no escapes, so code style rules for quotes in JavaScript do not cover
    /// them. Mixed quotes in JSX look careless and make searches harder.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```jsx
    /// <a b='c' />;
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <a b="c" />;
    /// <a b='"' />;
    /// ```
    JsxQuotes,
    eslint,
    style,
    fix = fix,
    config = Mode,
    version = "1.100.0",
    short_description =
        "Enforce the consistent use of either double or single quotes in JSX attributes.",
);

impl Rule for JsxQuotes {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Mode>>(value).map(|mode| Self(mode.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXAttribute(attribute) = node.kind() else { return };
        let Some(JSXAttributeValue::StringLiteral(literal)) = &attribute.value else { return };
        let (quote, quote_text, other, description) = match self.0 {
            Mode::PreferDouble => ('"', "\"", "'", "singlequote"),
            Mode::PreferSingle => ('\'', "'", "\"", "doublequote"),
        };
        let raw = ctx.source_range(literal.span);
        // Also a quote that the text spells as `&quot;`
        if raw.starts_with(quote) || jsx_attribute_text(literal, ctx).contains(quote) {
            return;
        }
        ctx.diagnostic_with_fix(
            OxcDiagnostic::warn(format!("Unexpected usage of {description}."))
                .with_label(literal.span),
            |fixer| fixer.replace(literal.span, raw.cow_replace(other, quote_text).into_owned()),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxQuotes>();
}
