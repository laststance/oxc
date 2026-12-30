use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::eslint_react_dom::{dom_element_type, find_attribute, is_child_content},
    rule::Rule,
};

/// Elements that HTML closes by itself.
const VOID_ELEMENTS: [&str; 16] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "keygen", "link", "menuitem",
    "meta", "param", "source", "track", "wbr",
];

#[derive(Debug, Default, Clone)]
pub struct DomNoVoidElementsWithChildren;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `children` on void DOM elements such as `img`.
    ///
    /// ### Why is this bad?
    ///
    /// React throws, since a void element cannot hold content.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <br>text</br>
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <br />
    /// ```
    DomNoVoidElementsWithChildren,
    eslint_react,
    correctness,
    version = "1.100.0",
    short_description = "Disallow `children` on void elements.",
);

impl Rule for DomNoVoidElementsWithChildren {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXElement(element) = node.kind() else { return };
        let element_type = dom_element_type(ctx, element);
        if !VOID_ELEMENTS.contains(&element_type.as_str()) {
            return;
        }
        if element.children.iter().any(|child| is_child_content(child, ctx))
            || find_attribute(element, "children").is_some()
            || find_attribute(element, "dangerouslySetInnerHTML").is_some()
        {
            ctx.diagnostic(
                OxcDiagnostic::warn(format!(
                    "'{element_type}' is a void element tag and must not have children."
                ))
                .with_label(element.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<DomNoVoidElementsWithChildren>();
}
