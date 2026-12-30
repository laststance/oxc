use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::eslint_react_dom::{find_attribute, is_child_content},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct DomNoDangerouslySetInnerhtmlWithChildren;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `dangerouslySetInnerHTML` together with `children`.
    ///
    /// ### Why is this bad?
    ///
    /// React throws when an element has both.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <div dangerouslySetInnerHTML={{ __html: html }}>text</div>
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <div dangerouslySetInnerHTML={{ __html: html }} />
    /// ```
    DomNoDangerouslySetInnerhtmlWithChildren,
    eslint_react,
    correctness,
    version = "1.100.0",
    short_description = "Disallow `dangerouslySetInnerHTML` with `children`.",
);

impl Rule for DomNoDangerouslySetInnerhtmlWithChildren {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXElement(element) = node.kind() else { return };
        if find_attribute(element, "dangerouslySetInnerHTML").is_none() {
            return;
        }
        // A `children` prop wins over nested content
        let Some(children) =
            find_attribute(element, "children").map(|attribute| attribute.span).or_else(|| {
                element
                    .children
                    .iter()
                    .find(|child| is_child_content(child, ctx))
                    .map(GetSpan::span)
            })
        else {
            return;
        };
        ctx.diagnostic(
            OxcDiagnostic::warn(
                "A DOM component cannot use both children and 'dangerouslySetInnerHTML'.",
            )
            .with_label(children),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<DomNoDangerouslySetInnerhtmlWithChildren>();
}
