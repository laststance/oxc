use oxc_ast::{AstKind, ast::Argument};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        browser_security_b::{Member, identifier_name},
        browser_security_b_navigation::{
            Seen, is_anchored_host_guard, is_guarded_destination, is_origin_equality_guard,
            is_relative_path_guard, is_router_object, is_steerable_url_value,
        },
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct RequireUrlValidation;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a check before `window.open` or a router navigation goes to a URL that someone
    /// else can choose.
    ///
    /// ### Why is this bad?
    ///
    /// A crafted link sends the user to the attacker's site from a page they trust.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// window.open(new URLSearchParams(location.search).get("next"));
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// window.open("https://example.com/help");
    /// ```
    RequireUrlValidation,
    browser_security,
    correctness,
    version = "1.100.0",
    short_description = "Require URL validation before navigation.",
);

impl Rule for RequireUrlValidation {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::CallExpression(call) = node.kind() else { return };
        let Some(callee) = Member::of(&call.callee) else { return };
        let Some(url) = call.arguments.first().and_then(Argument::as_expression) else { return };
        let semantic = ctx.semantic();
        let is_open = callee.property_name().is_some_and(|method| method == "open")
            && matches!(
                identifier_name(callee.object),
                Some("window" | "self" | "globalThis" | "top" | "parent")
            );
        let is_router_navigation = callee.is_named_one_of(&["push", "replace"])
            && is_router_object(callee.object, semantic);
        if !(is_open || is_router_navigation)
            || !is_steerable_url_value(url, semantic, &mut Seen::default())
        {
            return;
        }
        let proves_safe = |test| {
            is_anchored_host_guard(test, semantic)
                || is_relative_path_guard(test, semantic)
                || is_origin_equality_guard(test, semantic)
        };
        if is_guarded_destination(node.id(), url, semantic, proves_safe) {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn("🔒 CWE-601 OWASP:A01-Broken CVSS:6.1 | Unvalidated URL used for navigation - this is a security risk | HIGH\n   Fix: Validate URLs before using them for navigation | https://cwe.mitre.org/data/definitions/601.html")
                .with_label(call.span),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<RequireUrlValidation>();
}
