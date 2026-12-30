use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::eslint_react_dom::{attribute_string, dom_element_type, find_attribute},
    fixer::RuleFixer,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct DomNoUnsafeTargetBlank {
    /// Allow `rel="noopener"` without `noreferrer`, which keeps the referrer.
    allow_referrer: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `target="_blank"` on an external link without `rel="noreferrer"`.
    ///
    /// ### Why is this bad?
    ///
    /// The opened page can learn where the visitor came from, and in old browsers it can
    /// control this page.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <a href="https://example.com" target="_blank">Open</a>
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <a href="https://example.com" target="_blank" rel="noreferrer">Open</a>
    /// ```
    DomNoUnsafeTargetBlank,
    eslint_react,
    suspicious,
    suggestion,
    config = DomNoUnsafeTargetBlank,
    version = "1.100.0",
    short_description = "Disallow `target=\"_blank\"` without `rel=\"noreferrer\"`.",
);

impl Rule for DomNoUnsafeTargetBlank {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXElement(element) = node.kind() else { return };
        if dom_element_type(ctx, element) != "a" {
            return;
        }
        let value_of = |name: &str| {
            find_attribute(element, name).and_then(|attribute| attribute_string(ctx, attribute))
        };
        let external = lazy_regex::regex!(r"^(?:(?-u:\w)+:|//)");
        if value_of("target").is_none_or(|target| target != "_blank")
            || value_of("href")
                .is_none_or(|href| !(href.starts_with("https://") || external.is_match(&href)))
        {
            return;
        }
        let required = if self.allow_referrer { "rel=\"noopener\"" } else { "rel=\"noreferrer\"" };
        let opening = &element.opening_element;
        let fixer = RuleFixer::new(FixKind::Suggestion, ctx);
        let (span, fix) = match find_attribute(element, "rel") {
            None => {
                // A spread counts as the last attribute too
                let after = opening.attributes.last().map_or(opening.name.span(), GetSpan::span);
                (opening.span, fixer.insert_text_after_range(after, format!(" {required}")))
            }
            Some(rel) => {
                let noreferrer = lazy_regex::regex!(r"(?-u:\b)noreferrer(?-u:\b)");
                let noopener = lazy_regex::regex!(r"(?-u:\b)noopener(?-u:\b)");
                let is_safe = attribute_string(ctx, rel).is_some_and(|value| {
                    noreferrer.is_match(&value) || self.allow_referrer && noopener.is_match(&value)
                });
                if is_safe {
                    return;
                }
                (rel.span, fixer.replace(rel.span, required))
            }
        };
        ctx.diagnostic_with_suggestions(
            OxcDiagnostic::warn(format!(
                "Using 'target=\"_blank\"' on an external link without '{required}' is a security risk."
            ))
            .with_label(span),
            [fix.with_message(format!("Add '{required}' to the link to prevent security risks."))],
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<DomNoUnsafeTargetBlank>();
}
