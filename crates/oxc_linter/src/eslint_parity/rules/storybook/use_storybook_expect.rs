use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{context::LintContext, eslint_parity::utils::storybook::imports_name, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct UseStorybookExpect;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a story file that calls `expect` to import it from Storybook.
    ///
    /// ### Why is this bad?
    ///
    /// A global `expect` does not report to the interactions panel of Storybook.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// Default.play = async () => expect(1).toBe(1);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import { expect } from 'storybook/test';
    /// Default.play = async () => expect(1).toBe(1);
    /// ```
    UseStorybookExpect,
    storybook,
    correctness,
    version = "1.100.0",
    short_description = "Require `expect` to come from Storybook.",
);

impl Rule for UseStorybookExpect {
    fn run_once(&self, ctx: &LintContext<'_>) {
        let imported = ctx.nodes().iter().any(|node| {
            matches!(node.kind(), AstKind::ImportDeclaration(import)
                if matches!(
                    import.source.value.as_str(),
                    Some("@storybook/jest" | "@storybook/test" | "storybook/test")
                ) && imports_name(import, "expect"))
        });
        if imported {
            return;
        }
        for node in ctx.nodes() {
            if let AstKind::CallExpression(call) = node.kind()
                && let Expression::Identifier(callee) = call.callee.without_parentheses()
                && callee.name == "expect"
            {
                ctx.diagnostic(
                    OxcDiagnostic::warn("Do not use global expect directly in the story. You should import it from `@storybook/test` (preferrably) or `@storybook/jest` instead.")
                        .with_label(callee.span),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<UseStorybookExpect>();
}
