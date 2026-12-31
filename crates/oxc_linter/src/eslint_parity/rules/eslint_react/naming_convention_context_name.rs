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
pub struct NamingConventionContextName;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires names that hold a `createContext` result to look like a component and end with
    /// `Context`.
    ///
    /// ### Why is this bad?
    ///
    /// A context renders as a component, and the suffix tells readers what it is.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const theme = createContext("light");
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const ThemeContext = createContext("light");
    /// ```
    NamingConventionContextName,
    eslint_react,
    style,
    version = "1.100.0",
    short_description = "Require context names to end with `Context`.",
);

impl Rule for NamingConventionContextName {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if !matches!(node.kind(), AstKind::CallExpression(_)) {
            return;
        }
        // The original skips a file that never spells the name out
        if !is_api_call(node.kind(), "createContext", ctx)
            || !ctx.source_text().contains("createContext")
        {
            return;
        }
        let Some((span, name)) = naming_target(node.kind(), ctx) else { return };
        if name.starts_with(|char: char| char.is_ascii_uppercase()) && name.ends_with("Context") {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn(
                "A context name must be a valid component name with the suffix 'Context'.",
            )
            .with_label(span),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NamingConventionContextName>();
}
