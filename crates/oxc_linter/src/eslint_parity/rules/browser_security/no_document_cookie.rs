use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::browser_security::{Member, MemberKey, global_object},
    rule::Rule,
};

const MESSAGE: &str = "🔒 CWE-1004 OWASP:A02-Security CVSS:3.1 | Writing document.cookie builds the cookie from a string, where a missing Secure or SameSite attribute is a typo nobody sees. A cookie set from script is also readable by every script on the page. | LOW\n   Fix: Use cookieStore.set({ name, value, sameSite: \"strict\" }), or set the cookie server-side with HttpOnly. | https://developer.mozilla.org/en-US/docs/Web/API/Cookie_Store_API";

#[derive(Debug, Default, Clone)]
pub struct NoDocumentCookie;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows writing `document.cookie`.
    ///
    /// ### Why is this bad?
    ///
    /// A cookie written as a string can miss `Secure` or `SameSite` without anyone noticing,
    /// and every script on the page can read it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// document.cookie = "theme=dark";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// cookieStore.set({ name: "theme", value: "dark", sameSite: "strict" });
    /// ```
    NoDocumentCookie,
    browser_security,
    restriction,
    version = "1.100.0",
    short_description = "Disallow writing `document.cookie`.",
);

impl Rule for NoDocumentCookie {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::AssignmentExpression(assignment) = node.kind() else { return };
        let Some(member) = Member::of_target(&assignment.left) else { return };
        // The original reads a computed key only when it is a quoted string
        let is_cookie = match member.key {
            MemberKey::Identifier(name) => name == "cookie",
            MemberKey::Computed(oxc_ast::ast::Expression::StringLiteral(key)) => {
                key.value == "cookie"
            }
            MemberKey::Computed(_) | MemberKey::Private(_) => false,
        };
        if is_cookie && global_object(member.object, &["document"]).is_some() {
            ctx.diagnostic(OxcDiagnostic::warn(MESSAGE).with_label(assignment.span));
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoDocumentCookie>();
}
