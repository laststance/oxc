use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_str::CompactStr;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::browser_security_b::key_name,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoAllowArbitraryLoads(Box<Config>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Configuration keys that disable transport security; replaces the Apple ATS vocabulary.
    insecure_load_keys: Vec<CompactStr>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            insecure_load_keys: [
                "NSAllowsArbitraryLoads",
                "NSAllowsArbitraryLoadsInWebContent",
                "NSAllowsArbitraryLoadsForMedia",
                "NSAllowsLocalNetworking",
                "NSExceptionAllowsInsecureHTTPLoads",
                "NSThirdPartyExceptionAllowsInsecureHTTPLoads",
            ]
            .map(CompactStr::from)
            .to_vec(),
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports an object property that turns App Transport Security off, such as
    /// `NSAllowsArbitraryLoads: true`.
    ///
    /// ### Why is this bad?
    ///
    /// The app may then load cleartext HTTP, which anyone on the network can read and rewrite.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// export default { ios: { infoPlist: { NSAllowsArbitraryLoads: true } } };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// export default { ios: { infoPlist: { NSAllowsArbitraryLoads: false } } };
    /// ```
    NoAllowArbitraryLoads,
    browser_security,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow configuration that allows insecure loads.",
);

impl Rule for NoAllowArbitraryLoads {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::ObjectProperty(property) = node.kind() else { return };
        // Only a written `true` counts, not a truthy value
        let Expression::BooleanLiteral(value) = property.value.without_parentheses() else {
            return;
        };
        if !value.value {
            return;
        }
        let Some(key) = key_name(&property.key) else { return };
        if !self.0.insecure_load_keys.iter().any(|opt_out| opt_out.as_str() == key) {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn(format!(
                "🔒 CWE-295 OWASP:A02-Security CVSS:7.4 | App Transport Security is disabled: \"{key}: true\" lets the app load cleartext HTTP, so any network attacker can read and rewrite its traffic. | HIGH\n   Fix: Remove the opt-out and serve over HTTPS, or scope it to one host with NSExceptionDomains. | https://cwe.mitre.org/data/definitions/295.html"
            ))
            .with_label(property.span),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoAllowArbitraryLoads>();
}
