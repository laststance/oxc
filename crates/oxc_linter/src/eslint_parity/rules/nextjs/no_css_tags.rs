use oxc_ast::{AstKind, ast::JSXAttributeValue};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::nextjs::{attribute_name, attributes, element_name, string_value},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoCssTags;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a `<link rel="stylesheet">` tag that loads a local style sheet.
    ///
    /// ### Why is this bad?
    ///
    /// Next.js bundles and splits the CSS that you `import`. A `<link>` tag skips that.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <link href="/_next/static/css/styles.css" rel="stylesheet" />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <link href="https://fonts.googleapis.com/css?family=Open+Sans" rel="stylesheet" />
    /// ```
    NoCssTags,
    nextjs,
    correctness,
    version = "1.100.0",
    short_description = "Disallow manual style sheet tags.",
);

impl Rule for NoCssTags {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        if element_name(&element.name) != Some("link") {
            return;
        }
        let is_stylesheet = attributes(element).any(|attribute| {
            attribute_name(attribute) == Some("rel")
                && string_value(attribute, ctx).is_some_and(|value| value == "stylesheet")
        });
        // Only the first `href` that is written as a string counts
        let is_local = is_stylesheet
            && attributes(element).any(|attribute| {
                attribute_name(attribute) == Some("href")
                    && matches!(attribute.value, Some(JSXAttributeValue::StringLiteral(_)))
                    // `!/^https?/`
                    && string_value(attribute, ctx).is_some_and(|value| !value.starts_with("http"))
            });
        if is_local {
            ctx.diagnostic(
                OxcDiagnostic::warn(
                    "Do not include stylesheets manually. See: https://nextjs.org/docs/messages/no-css-tags",
                )
                .with_label(element.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoCssTags>();
}
