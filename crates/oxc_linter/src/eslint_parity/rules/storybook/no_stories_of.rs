use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode, context::LintContext, eslint_parity::utils::storybook::is_identifier_name, rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoStoriesOf;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows importing `storiesOf`.
    ///
    /// ### Why is this bad?
    ///
    /// Storybook 8 removed `storiesOf`. Stories are written in Component Story Format now.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import { storiesOf } from '@storybook/react';
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// export default { component: Button };
    /// export const Primary = {};
    /// ```
    NoStoriesOf,
    storybook,
    correctness,
    version = "1.100.0",
    short_description = "Disallow the removed `storiesOf` API.",
);

impl Rule for NoStoriesOf {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if let AstKind::ImportSpecifier(specifier) = node.kind()
            && is_identifier_name(&specifier.imported, "storiesOf")
        {
            ctx.diagnostic(
                OxcDiagnostic::warn("storiesOf was removed in Storybook 8.0; use CSF instead.")
                    .with_label(specifier.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoStoriesOf>();
}
