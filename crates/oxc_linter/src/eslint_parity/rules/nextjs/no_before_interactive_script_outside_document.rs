use cow_utils::CowUtils;
use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::nextjs::{
        after_pages, default_import_before, element_name, find_attribute, parse_path, string_value,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoBeforeInteractiveScriptOutsideDocument;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows the `beforeInteractive` strategy of `next/script` outside of `pages/_document`.
    ///
    /// ### Why is this bad?
    ///
    /// In other files of the `pages` folder, the script does not load before the page.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule, in `pages/index.js`:
    /// ```jsx
    /// import Script from 'next/script'
    /// const a = <Script src="/a.js" strategy="beforeInteractive" />
    /// ```
    ///
    /// Examples of **correct** code for this rule, in `pages/index.js`:
    /// ```jsx
    /// import Script from 'next/script'
    /// const a = <Script src="/a.js" strategy="afterInteractive" />
    /// ```
    NoBeforeInteractiveScriptOutsideDocument,
    nextjs,
    correctness,
    version = "1.100.0",
    short_description = "Disallow `beforeInteractive` outside of `pages/_document`.",
);

impl Rule for NoBeforeInteractiveScriptOutsideDocument {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        let is_before_interactive = find_attribute(element, "strategy")
            .and_then(|attribute| string_value(attribute, ctx))
            .is_some_and(|strategy| strategy == "beforeInteractive");
        if !is_before_interactive {
            return;
        }
        let filename = ctx.file_path().to_string_lossy();
        // The rule is off in the `app` folder
        if filename.cow_replace('\\', "/").contains("/app/") {
            return;
        }
        let Some(script) =
            default_import_before(ctx.nodes().program(), "next/script", element.span.start)
        else {
            return;
        };
        if element_name(&element.name) != Some(script)
            || after_pages(&filename)
                .is_some_and(|part| parse_path(part).1.starts_with("_document"))
        {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn(
                "`next/script`'s `beforeInteractive` strategy should not be used outside of `pages/_document.js`. See: https://nextjs.org/docs/messages/no-before-interactive-script-outside-document",
            )
            .with_label(element.span),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoBeforeInteractiveScriptOutsideDocument>();
}
