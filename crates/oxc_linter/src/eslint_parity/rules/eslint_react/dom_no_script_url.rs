use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    AstNode, context::LintContext, eslint_parity::utils::eslint_react_dom::attribute_string,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct DomNoScriptUrl;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `javascript:` URLs as attribute values.
    ///
    /// ### Why is this bad?
    ///
    /// Such a URL runs code, which lets injected values run scripts.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <a href="javascript:void(0)">Open</a>
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <button type="button" onClick={open}>Open</button>
    /// ```
    DomNoScriptUrl,
    eslint_react,
    suspicious,
    version = "1.100.0",
    short_description = "Disallow `javascript:` URLs.",
);

impl Rule for DomNoScriptUrl {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXAttribute(attribute) = node.kind() else { return };
        let Some(value) = &attribute.value else { return };
        // Browsers skip leading control characters and ignore tabs and line breaks
        let script = lazy_regex::regex!(
            r"(?i)^[\x00-\x1F ]*j[\t\n\r]*a[\t\n\r]*v[\t\n\r]*a[\t\n\r]*s[\t\n\r]*c[\t\n\r]*r[\t\n\r]*i[\t\n\r]*p[\t\n\r]*t[\t\n\r]*:"
        );
        if attribute_string(ctx, attribute).is_some_and(|url| script.is_match(&url)) {
            ctx.diagnostic(
                OxcDiagnostic::warn(
                    "Using a `javascript:` URL is a security risk and should be avoided.",
                )
                .with_label(value.span()),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<DomNoScriptUrl>();
}
