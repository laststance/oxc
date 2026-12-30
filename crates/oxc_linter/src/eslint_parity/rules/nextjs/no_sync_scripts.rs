use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::nextjs::{element_name, find_attribute},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoSyncScripts;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a `<script src>` tag without `async` or `defer`.
    ///
    /// ### Why is this bad?
    ///
    /// A synchronous script blocks the page until it has loaded and run.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <script src="https://example.com/a.js" />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <script src="https://example.com/a.js" async />
    /// ```
    NoSyncScripts,
    nextjs,
    correctness,
    version = "1.100.0",
    short_description = "Disallow synchronous scripts.",
);

impl Rule for NoSyncScripts {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        if element_name(&element.name) != Some("script") {
            return;
        }
        let has = |name| find_attribute(element, name).is_some();
        if has("src") && !has("async") && !has("defer") {
            ctx.diagnostic(
                OxcDiagnostic::warn(
                    "Synchronous scripts should not be used. See: https://nextjs.org/docs/messages/no-sync-scripts",
                )
                .with_label(element.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoSyncScripts>();
}
