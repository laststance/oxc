use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::laststance_react_next::{
        function_id, is_react_19_or_later, unchained_callee_name,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoForwardRef;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `forwardRef`. It only runs if `settings['react-x'].version` is 19 or later,
    /// which is the default.
    ///
    /// ### Why is this bad?
    ///
    /// React 19 passes `ref` as a normal prop, so the wrapper is not needed.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// const Input = forwardRef((props, ref) => <input ref={ref} />);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// const Input = ({ ref }) => <input ref={ref} />;
    /// ```
    NoForwardRef,
    laststance_react_next,
    restriction,
    version = "1.100.0",
    short_description = "Disallow `forwardRef` in favor of passing `ref` as a prop.",
);

impl Rule for NoForwardRef {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::CallExpression(call) = node.kind() else { return };
        // The original skips files that never spell the name, even if a `\u` escape does
        if unchained_callee_name(&call.callee) != Some("forwardRef")
            || !ctx.source_text().contains("forwardRef")
            || !is_react_19_or_later(ctx)
        {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn(
                "In React 19, 'forwardRef' is no longer necessary. Pass 'ref' as a prop instead.",
            )
            .with_label(function_id(node.id(), ctx).map_or(call.span, |id| id.span)),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoForwardRef>();
}
