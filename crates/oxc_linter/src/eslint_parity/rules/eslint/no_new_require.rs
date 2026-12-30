use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode, context::LintContext, eslint_parity::utils::estree_nodes::identifier_name, rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoNewRequire;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `new require(...)`.
    ///
    /// ### Why is this bad?
    ///
    /// `new require("app-header")` creates an object from `require` itself, and not from the module
    /// that it loads. The code often means `new (require("app-header"))()`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// var appHeader = new require("app-header");
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// var AppHeader = require("app-header");
    /// var appHeader = new AppHeader();
    /// ```
    NoNewRequire,
    eslint,
    restriction,
    version = "1.100.0",
    short_description = "Disallow `new` operators with calls to `require`.",
);

impl Rule for NoNewRequire {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::NewExpression(expression) = node.kind() else { return };
        if identifier_name(&expression.callee) == Some("require") {
            ctx.diagnostic(
                OxcDiagnostic::warn("Unexpected use of new with require.")
                    .with_label(expression.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoNewRequire>();
}
