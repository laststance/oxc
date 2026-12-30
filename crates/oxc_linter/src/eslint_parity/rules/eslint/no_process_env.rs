use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode, context::LintContext, eslint_parity::utils::estree_nodes::identifier_name, rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoProcessEnv;



declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `process.env`.
    ///
    /// ### Why is this bad?
    ///
    /// Reading environment variables all over the code hides what the program depends on. One
    /// config file that reads them keeps this in one place.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// if (process.env.NODE_ENV === "development") {
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import config from "./config";
    ///
    /// if (config.env === "development") {
    /// }
    /// ```
    NoProcessEnv,
    eslint,
    restriction,
    version = "1.100.0",
    short_description = "Disallow the use of `process.env`.",
);

impl Rule for NoProcessEnv {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let (object, name, span) = match node.kind() {
            AstKind::StaticMemberExpression(member) => {
                (&member.object, &member.property.name, member.span)
            }
            AstKind::PrivateFieldExpression(member) => {
                (&member.object, &member.field.name, member.span)
            }
            _ => return,
        };
        if name == "env" && identifier_name(object) == Some("process") {
            ctx.diagnostic(
                OxcDiagnostic::warn("Unexpected use of process.env.").with_label(span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoProcessEnv>();
}
