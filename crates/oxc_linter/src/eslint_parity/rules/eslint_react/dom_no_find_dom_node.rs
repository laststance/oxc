use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode, context::LintContext, eslint_parity::utils::eslint_react_dom::is_react_dom_call,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct DomNoFindDomNode;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `findDOMNode`.
    ///
    /// ### Why is this bad?
    ///
    /// `findDOMNode` is deprecated, and React 19 removed it. A ref gives the same element.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import { findDOMNode } from "react-dom";
    /// findDOMNode(this).focus();
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const ref = useRef(null);
    /// ref.current.focus();
    /// ```
    DomNoFindDomNode,
    eslint_react,
    correctness,
    version = "1.100.0",
    short_description = "Disallow `findDOMNode`.",
);

impl Rule for DomNoFindDomNode {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::CallExpression(call) = node.kind() else { return };
        // The original skips a file that never spells the name out
        if is_react_dom_call(
            &call.callee,
            ctx.nodes().program(),
            "findDOMNode",
            &["React", "ReactDOM"],
            true,
        ) && ctx.source_text().contains("findDOMNode")
        {
            ctx.diagnostic(
                OxcDiagnostic::warn("[Deprecated] Use alternatives instead.").with_label(call.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<DomNoFindDomNode>();
}
