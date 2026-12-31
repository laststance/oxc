use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        eslint_react::{climb_type_expressions, is_property},
        eslint_react_dom::is_react_dom_call,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct DomNoRenderReturnValue;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows reading the return value of `ReactDOM.render`.
    ///
    /// ### Why is this bad?
    ///
    /// The value is a legacy instance that React may stop returning.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const instance = ReactDOM.render(<App />, container);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// ReactDOM.render(<App ref={setInstance} />, container);
    /// ```
    DomNoRenderReturnValue,
    eslint_react,
    correctness,
    version = "1.100.0",
    short_description = "Disallow the return value of `ReactDOM.render`.",
);

impl Rule for DomNoRenderReturnValue {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::CallExpression(call) = node.kind() else { return };
        if !is_react_dom_call(&call.callee, ctx.nodes().program(), "render", &["ReactDOM"], false)
            || !ctx.source_text().contains("render")
        {
            return;
        }
        let (_, parent) = climb_type_expressions(node.kind(), ctx);
        // These take the value. ESTree calls all of the property forms `Property`.
        let is_used = is_property(parent)
            || matches!(
                parent,
                AstKind::VariableDeclarator(_)
                    | AstKind::ReturnStatement(_)
                    | AstKind::ArrowFunctionExpression(_)
                    | AstKind::AssignmentExpression(_)
            );
        if is_used {
            ctx.diagnostic(
                OxcDiagnostic::warn("Do not depend on the return value from 'ReactDOM.render'.")
                    .with_label(call.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<DomNoRenderReturnValue>();
}
