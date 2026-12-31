use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::eslint_react::{is_api_call, naming_target},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NamingConventionIdName;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires names that hold a `useId` result to be `id` or end with `Id`.
    ///
    /// ### Why is this bad?
    ///
    /// One naming habit shows readers where an ID comes from and what it is for.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const label = useId();
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const labelId = useId();
    /// ```
    NamingConventionIdName,
    eslint_react,
    style,
    version = "1.100.0",
    short_description = "Require `useId` names to end with `Id`.",
);

impl Rule for NamingConventionIdName {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if !matches!(node.kind(), AstKind::CallExpression(_)) {
            return;
        }
        // The original skips a file that never spells the name out
        if !is_api_call(node.kind(), "useId", ctx) || !ctx.source_text().contains("useId") {
            return;
        }
        let Some((span, name)) = naming_target(node.kind(), ctx) else { return };
        if name.ends_with("Id") || name == "id" {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn(
                "An identifier assigned from 'useId' must be named 'id' or end with 'Id'.",
            )
            .with_label(span),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NamingConventionIdName>();
}
