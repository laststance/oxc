use cow_utils::CowUtils;
use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::jsx_a11y::{NoOptions, Prop, attribute_name, literal_prop_value},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct TabindexNoPositive;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a `tabIndex` above 0.
    ///
    /// ### Why is this bad?
    ///
    /// It moves the element ahead of the page order, which confuses keyboard users.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <div tabIndex="1" />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <div tabIndex="0" />
    /// ```
    TabindexNoPositive,
    jsx_a11y,
    correctness,
    config = NoOptions,
    version = "1.100.0",
    short_description = "Disallow positive `tabIndex` values.",
);

impl Rule for TabindexNoPositive {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXAttribute(attribute) = node.kind() else { return };
        if attribute_name(&attribute.name).cow_to_uppercase() != "TABINDEX" {
            return;
        }
        // Only what is written out counts. `Number(value) > 0` is false for `NaN`
        if literal_prop_value(&Prop::Attribute(attribute), ctx).number() > 0.0 {
            ctx.diagnostic(
                OxcDiagnostic::warn("Avoid positive integer values for tabIndex.")
                    .with_label(attribute.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<TabindexNoPositive>();
}
