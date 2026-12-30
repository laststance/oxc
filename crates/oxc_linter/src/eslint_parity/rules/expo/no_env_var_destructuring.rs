use oxc_ast::{AstKind, ast::BindingPattern};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode, context::LintContext, eslint_parity::utils::expo::is_process_env, rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoEnvVarDestructuring;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows destructuring `process.env`.
    ///
    /// ### Why is this bad?
    ///
    /// Expo replaces `process.env.NAME` with its value at build time. It cannot replace a
    /// destructured name, so the app gets `undefined`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const { API_KEY } = process.env;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const API_KEY = process.env.API_KEY;
    /// ```
    NoEnvVarDestructuring,
    expo,
    correctness,
    version = "1.100.0",
    short_description = "Disallow destructuring of environment variables.",
);

impl Rule for NoEnvVarDestructuring {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::VariableDeclarator(declarator) = node.kind() else { return };
        let BindingPattern::ObjectPattern(pattern) = &declarator.id else { return };
        if !declarator.init.as_ref().is_some_and(is_process_env) {
            return;
        }
        let properties = pattern.properties.iter().map(|property| match &property.value {
            BindingPattern::BindingIdentifier(identifier) => identifier.name.as_str(),
            _ => "variables",
        });
        // A rest element has no value to name
        for value in properties.chain(pattern.rest.iter().map(|_| "variables")) {
            ctx.diagnostic(
                OxcDiagnostic::warn(format!(
                    "Unexpected destructuring. Cannot destructure {value} from process.env"
                ))
                .with_label(declarator.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoEnvVarDestructuring>();
}
