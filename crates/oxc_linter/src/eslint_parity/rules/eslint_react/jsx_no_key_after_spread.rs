use oxc_ast::{
    AstKind,
    ast::{JSXAttributeItem, JSXAttributeName},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode, context::LintContext, eslint_parity::utils::eslint_react_jsx::has_automatic_runtime,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct JsxNoKeyAfterSpread;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `key` after a spread attribute.
    ///
    /// ### Why is this bad?
    ///
    /// The automatic JSX runtime then falls back to `createElement`, which is slower.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <Item {...props} key={id} />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <Item key={id} {...props} />
    /// ```
    JsxNoKeyAfterSpread,
    eslint_react,
    perf,
    version = "1.100.0",
    short_description = "Disallow `key` after spread props.",
);

impl Rule for JsxNoKeyAfterSpread {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(opening) = node.kind() else { return };
        let mut keys = opening
            .attributes
            .iter()
            .skip_while(|item| !matches!(item, JSXAttributeItem::SpreadAttribute(_)))
            .filter_map(|item| match item {
                JSXAttributeItem::Attribute(attribute) => Some(attribute),
                JSXAttributeItem::SpreadAttribute(_) => None,
            })
            .filter(|attribute| {
                matches!(&attribute.name, JSXAttributeName::Identifier(name) if name.name == "key")
            })
            .peekable();
        // The original skips a file without `key=`, and other runtimes
        if keys.peek().is_none()
            || !lazy_regex::regex!(r"key[\s\u{feff}]*=").is_match(ctx.source_text())
            || !has_automatic_runtime(ctx)
        {
            return;
        }
        for key in keys {
            ctx.diagnostic(
                OxcDiagnostic::warn(
                    "Placing 'key' after spread props causes deoptimization when using the automatic JSX runtime. Put 'key' before any spread props.",
                )
                .with_label(key.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxNoKeyAfterSpread>();
}
