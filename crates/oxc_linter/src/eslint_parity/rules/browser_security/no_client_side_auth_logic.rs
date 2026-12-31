use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{Argument, Expression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;
use oxc_str::CompactStr;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        browser_security::{Member, global_object},
        browser_security_scope::{resolve_initializer, resolve_string_key},
        browser_security_sensitive::name_has_any_word,
        estree_nodes::identifier_name,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoClientSideAuthLogic(Box<Config>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Storage keys that mean an authorization decision, matched as whole words.
    auth_keywords: Vec<CompactStr>,
    /// Property names treated as credentials in a comparison.
    credential_properties: Vec<CompactStr>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            auth_keywords: [
                "admin",
                "authenticated",
                "authorized",
                "isAdmin",
                "isAuthenticated",
                "role",
            ]
            .map(CompactStr::from)
            .to_vec(),
            credential_properties: ["password", "secret", "token"].map(CompactStr::from).to_vec(),
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows deciding who the user is in the browser, from web storage or by comparing a
    /// password.
    ///
    /// ### Why is this bad?
    ///
    /// The visitor controls the browser and can change both.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// if (localStorage.getItem("isAdmin")) {
    ///   showAdminPanel();
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// if (await server.canSeeAdminPanel()) {
    ///   showAdminPanel();
    /// }
    /// ```
    NoClientSideAuthLogic,
    browser_security,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow authentication logic in client code.",
);

/// A value that a flag is compared with: `true`, `false`, `null` or `undefined`.
fn is_flag(expression: &Expression<'_>) -> bool {
    matches!(expression, Expression::BooleanLiteral(_) | Expression::NullLiteral(_))
        || identifier_name(expression) == Some("undefined")
}

/// Whether both sides read different fields of one object, such as a password and its repeat.
fn is_sibling_fields(left: &Expression<'_>, right: &Expression<'_>) -> bool {
    let (Some(left), Some(right)) = (Member::of(left), Member::of(right)) else { return false };
    let (left_name, right_name) = (left.property_name(), right.property_name());
    identifier_name(left.object).is_some()
        && identifier_name(left.object) == identifier_name(right.object)
        && left_name.is_some()
        && right_name.is_some()
        && left_name != right_name
}

impl NoClientSideAuthLogic {
    /// Whether the expression is `localStorage.getItem` of a key that names a role.
    fn is_auth_read<'a>(&self, expression: &'a Expression<'a>, ctx: &LintContext<'a>) -> bool {
        let Expression::CallExpression(call) = expression else { return false };
        let Some(callee) = Member::of(&call.callee) else { return false };
        callee.is_named_one_of(&["getItem"])
            && global_object(callee.object, &["localStorage", "sessionStorage"]).is_some()
            && call
                .arguments
                .first()
                .and_then(Argument::as_expression)
                .and_then(|key| resolve_string_key(key, ctx))
                .is_some_and(|key| name_has_any_word(&key, &self.0.auth_keywords))
    }

    /// Whether a test rests on such a read, looking through operators and variables.
    fn reads_auth_storage<'a>(
        &self,
        expression: &'a Expression<'a>,
        depth: u8,
        ctx: &LintContext<'a>,
    ) -> bool {
        if depth > 6 {
            return false;
        }
        let expression = expression.without_parentheses();
        if self.is_auth_read(expression, ctx) {
            return true;
        }
        let reads = |part| self.reads_auth_storage(part, depth + 1, ctx);
        match expression {
            Expression::UnaryExpression(unary) => reads(&unary.argument),
            Expression::BinaryExpression(binary) => reads(&binary.left) || reads(&binary.right),
            Expression::LogicalExpression(logical) => reads(&logical.left) || reads(&logical.right),
            Expression::PrivateInExpression(private) => reads(&private.right),
            Expression::Identifier(identifier) => {
                resolve_initializer(identifier, ctx).is_some_and(reads)
            }
            _ => false,
        }
    }

    /// Whether a test compares a password or token with something in the browser.
    fn is_credential_comparison(&self, test: &Expression<'_>) -> bool {
        let Expression::BinaryExpression(binary) = test.without_parentheses() else {
            return false;
        };
        let is_credential = |expression: &Expression<'_>| {
            Member::of(expression).and_then(|member| member.property_name()).is_some_and(|name| {
                self.0.credential_properties.iter().any(|property| property.as_str() == name)
            })
        };
        let left = binary.left.without_parentheses();
        let right = binary.right.without_parentheses();
        let left_is_credential = is_credential(left);
        (left_is_credential || is_credential(right))
            && !is_sibling_fields(left, right)
            && !is_flag(if left_is_credential { right } else { left })
    }
}

impl Rule for NoClientSideAuthLogic {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let test = match node.kind() {
            AstKind::IfStatement(statement) => &statement.test,
            AstKind::ConditionalExpression(conditional) => &conditional.test,
            _ => return,
        };
        if !self.reads_auth_storage(test, 0, ctx) && !self.is_credential_comparison(test) {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn("🔒 CWE-602 OWASP:A06-Insecure CVSS:6.5 | Authentication logic in client code - easily bypassed | CRITICAL\n   Fix: Move authentication checks to the server | https://cwe.mitre.org/data/definitions/602.html")
                .with_label(node.kind().span()),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoClientSideAuthLogic>();
}
