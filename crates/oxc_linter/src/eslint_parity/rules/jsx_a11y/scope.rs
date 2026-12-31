use cow_utils::CowUtils;
use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::jsx_a11y::{
        NoOptions, attribute_name, is_dom_element, parent_element_type,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct Scope;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Allows the `scope` attribute on `<th>` only.
    ///
    /// ### Why is this bad?
    ///
    /// Screen readers can misread a table with `scope` on another element.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <div scope />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <th scope="col" />
    /// ```
    Scope,
    jsx_a11y,
    correctness,
    config = NoOptions,
    version = "1.100.0",
    short_description = "Disallow `scope` outside of `<th>`.",
);

impl Rule for Scope {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXAttribute(attribute) = node.kind() else { return };
        if attribute_name(&attribute.name).cow_to_uppercase() != "SCOPE" {
            return;
        }
        // Components can render a `th`
        let Some(element_type) = parent_element_type(node, ctx) else { return };
        if !is_dom_element(&element_type) || element_type == "th" {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn("The scope prop can only be used on <th> elements.")
                .with_label(attribute.span),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<Scope>();
}
