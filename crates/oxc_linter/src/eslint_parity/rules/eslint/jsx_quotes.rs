use cow_utils::CowUtils;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::JSXAttributeValue};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_syntax::xml_entities::decode_entity;

use crate::{
    AstNode,
    context::LintContext,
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
        let inner = &raw[1..raw.len() - 1];
        if raw.starts_with(quote)
            || inner.contains(quote)
            || has_entity_for(inner, quote, ctx.source_type().is_typescript())
        {
            return;
        }
        ctx.diagnostic_with_fix(
            OxcDiagnostic::warn(format!("Unexpected usage of {description}."))
                .with_label(literal.span),
            |fixer| fixer.replace(literal.span, raw.cow_replace(other, quote_text).into_owned()),
        );
    }
}

/// Whether `text` holds an entity such as `&quot;` that stands for `quote`.
///
/// ESLint looks for the quote in the decoded value, while Oxc keeps JSX strings as written.
/// The two parsers that ESLint uses decode long entities in different ways.
fn has_entity_for(text: &str, quote: char, is_typescript: bool) -> bool {
    text.match_indices('&').any(|(start, _)| {
        let rest = &text[start + 1..];
        let Some(end) = rest.find(';') else { return false };
        let word = &rest[..end];
        if is_typescript {
            return decode_entity(word).is_some_and(|char| char.to_u32() == quote as u32);
        }
        // acorn-jsx gives up after ten characters, and keeps the low 16 bits of a number
        if word.encode_utf16().count() >= 10 {
            return false;
        }
        let number = match word.strip_prefix('#').map(|number| (number, number.strip_prefix('x'))) {
            Some((_, Some(hex))) => u32::from_str_radix(hex, 16),
            Some((decimal, None)) => decimal.parse(),
            None => return decode_entity(word).is_some_and(|char| char.to_u32() == quote as u32),
        };
        // `from_str_radix` accepts a leading `+`
        !word.contains('+') && number.is_ok_and(|number| number & 0xFFFF == quote as u32)
    })
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxQuotes>();
}
