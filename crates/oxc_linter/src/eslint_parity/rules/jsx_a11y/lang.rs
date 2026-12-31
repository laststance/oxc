use cow_utils::CowUtils;
use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        jsx_a11y::{
            NoOptions, Prop, Value, attribute_name, literal_prop_value, parent_element_type,
        },
        language_tags::is_valid_language_tag,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct Lang;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a valid language tag in the `lang` attribute of `<html>`.
    ///
    /// ### Why is this bad?
    ///
    /// With a wrong tag, screen readers pronounce the page wrongly.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <html lang="foo" />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <html lang="en-US" />
    /// ```
    Lang,
    jsx_a11y,
    correctness,
    config = NoOptions,
    version = "1.100.0",
    short_description = "Require a valid `lang` value.",
);

impl Rule for Lang {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXAttribute(attribute) = node.kind() else { return };
        if attribute_name(&attribute.name).cow_to_uppercase() != "LANG"
            // The original also takes the empty name, which only a setting can give
            || !matches!(parent_element_type(node, ctx).as_deref(), Some("html" | ""))
        {
            return;
        }
        let is_invalid = match literal_prop_value(&Prop::Attribute(attribute), ctx) {
            Value::Undefined => true,
            Value::String(tag) => !is_valid_language_tag(&tag),
            // `null` stands for what is not written out, and the original throws on other values
            _ => false,
        };
        if is_invalid {
            ctx.diagnostic(
                OxcDiagnostic::warn("lang attribute must have a valid value.")
                    .with_label(attribute.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<Lang>();
}
