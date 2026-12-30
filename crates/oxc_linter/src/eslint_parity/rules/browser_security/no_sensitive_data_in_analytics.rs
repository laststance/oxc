use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{Argument, Expression, ObjectPropertyKind},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};
use oxc_str::CompactStr;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        browser_security::key_name,
        browser_security_scope::resolve_initializer,
        browser_security_sensitive::{is_analytics_call, name_has_any_word},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoSensitiveDataInAnalytics(Box<Config>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Field names treated as PII, matched as whole words against the payload key.
    sensitive_fields: Vec<CompactStr>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            sensitive_fields: [
                "email",
                "ssn",
                "credit card",
                "card number",
                "creditcard",
                "cardnumber",
                "password",
                "passwd",
                "phone",
                "address",
                "dob",
                "birthdate",
                "passport",
                "national id",
            ]
            .map(CompactStr::from)
            .to_vec(),
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows sending a personal field, such as an email address, to an analytics service.
    ///
    /// ### Why is this bad?
    ///
    /// The service stores it outside your control, which privacy law does not allow without
    /// consent.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// analytics.track("signup", { email });
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// analytics.track("signup", { plan });
    /// ```
    NoSensitiveDataInAnalytics,
    browser_security,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow sending personal data to analytics services.",
);

impl NoSensitiveDataInAnalytics {
    /// Reports each personal key in the object that the expression is or holds.
    fn scan<'a>(
        &self,
        expression: &'a Expression<'a>,
        seen: &mut FxHashSet<Span>,
        ctx: &LintContext<'a>,
    ) {
        let expression = expression.without_parentheses();
        if !seen.insert(expression.span()) {
            return;
        }
        if let Expression::Identifier(identifier) = expression {
            if let Some(init) = resolve_initializer(identifier, ctx) {
                self.scan(init, seen, ctx);
            }
            return;
        }
        let Expression::ObjectExpression(object) = expression else { return };
        for property in &object.properties {
            // A method is a function, which has nothing to scan
            let (key, value, span) = match property {
                ObjectPropertyKind::ObjectProperty(property) => {
                    (&property.key, Some(&property.value), property.span)
                }
                ObjectPropertyKind::MethodProperty(property) => {
                    (&property.key, None, property.span)
                }
                ObjectPropertyKind::SpreadProperty(_) => continue,
            };
            if key_name(key).is_some_and(|key| name_has_any_word(&key, &self.0.sensitive_fields)) {
                ctx.diagnostic(
                    OxcDiagnostic::warn("🔒 CWE-359 OWASP:A02-Security CVSS:5.3 | Sensitive field sent to analytics - this is a privacy violation | HIGH\n   Fix: Remove PII from analytics tracking data | https://cwe.mitre.org/data/definitions/359.html")
                        .with_label(span),
                );
            } else if let Some(value) = value {
                self.scan(value, seen, ctx);
            }
        }
    }
}

impl Rule for NoSensitiveDataInAnalytics {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::CallExpression(call) = node.kind() else { return };
        if !is_analytics_call::<&str>(call, &[]) {
            return;
        }
        // Each argument starts afresh, so one object passed twice reports twice
        for argument in call.arguments.iter().filter_map(Argument::as_expression) {
            self.scan(argument, &mut FxHashSet::default(), ctx);
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoSensitiveDataInAnalytics>();
}
