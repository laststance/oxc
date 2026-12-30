use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode, context::LintContext, eslint_parity::utils::eslint_react_dom::find_attribute,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct DomNoDangerouslySetInnerhtml;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows the `dangerouslySetInnerHTML` prop.
    ///
    /// ### Why is this bad?
    ///
    /// Raw HTML can carry scripts from user input into the page.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <div dangerouslySetInnerHTML={{ __html: comment }} />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <div>{comment}</div>
    /// ```
    DomNoDangerouslySetInnerhtml,
    eslint_react,
    restriction,
    version = "1.100.0",
    short_description = "Disallow `dangerouslySetInnerHTML`.",
);

impl Rule for DomNoDangerouslySetInnerhtml {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXElement(element) = node.kind() else { return };
        let Some(prop) = find_attribute(element, "dangerouslySetInnerHTML") else { return };
        ctx.diagnostic(
            OxcDiagnostic::warn("Using 'dangerouslySetInnerHTML' may have security implications.")
                .with_label(prop.span),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<DomNoDangerouslySetInnerhtml>();
}
