use std::borrow::Cow;

use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{Argument, Expression, ObjectPropertyKind, PropertyKey},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;
use oxc_str::CompactStr;

use crate::{
    AstNode,
    context::{ContextHost, LintContext},
    eslint_parity::utils::{
        browser_security::{Member, is_test_file},
        browser_security_sensitive::{
            BEARER_CREDENTIAL_TERMS, NON_BEARER_SECRET_TERMS, names_secret,
        },
        browser_security_storage::{is_idb_database, is_object_store, key_text},
        estree_nodes::identifier_name,
        js_text::js_text,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoSensitiveIndexeddb(Box<Config>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Skips test files.
    allow_in_tests: bool,
    /// Whole-word terms that mark a stored field as sensitive. Replaces the default vocabulary.
    sensitive_terms: Vec<CompactStr>,
    /// Extra terms that name a secret, added to the vocabulary.
    additional_patterns: Vec<CompactStr>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            allow_in_tests: true,
            sensitive_terms: NON_BEARER_SECRET_TERMS
                .into_iter()
                .chain(BEARER_CREDENTIAL_TERMS)
                .map(CompactStr::from)
                .collect(),
            additional_patterns: vec![],
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows storing a secret or a credential in IndexedDB.
    ///
    /// ### Why is this bad?
    ///
    /// Every script on the origin can read the database, so one injected script takes it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// database.createObjectStore("passwords");
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// database.createObjectStore("drafts");
    /// ```
    NoSensitiveIndexeddb,
    browser_security,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow storing sensitive data in IndexedDB.",
);

impl NoSensitiveIndexeddb {
    /// Reports `call` if `name` is sensitive.
    fn check(&self, name: &str, span: Span, ctx: &LintContext<'_>) {
        let terms: Vec<&str> = self
            .0
            .sensitive_terms
            .iter()
            .chain(&self.0.additional_patterns)
            .map(CompactStr::as_str)
            .collect();
        if !names_secret(name, &terms) {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn(format!(
                "🔒 CWE-922 OWASP:A02-Cryptographic CVSS:7.5 | Storing \"{name}\" in IndexedDB. IndexedDB is readable by any script on the origin, so an XSS reads it. | HIGH\n   Fix: Encrypt sensitive data before storing or use server-side storage. | https://cheatsheetseries.owasp.org/cheatsheets/HTML5_Security_Cheat_Sheet.html#local-storage"
            ))
            .with_label(span),
        );
    }
}

/// The name that a property of the stored object has.
fn property_name<'a>(key: &'a PropertyKey<'a>, ctx: &LintContext<'a>) -> Option<Cow<'a, str>> {
    match key {
        // Any identifier gives its own name, also a computed `[name]` below
        PropertyKey::StaticIdentifier(identifier) => Some(identifier.name.as_str().into()),
        PropertyKey::StaticStringLiteral(literal) => Some(js_text(literal.value)),
        PropertyKey::StaticNumericLiteral(_)
        | PropertyKey::StaticBigIntLiteral(_)
        | PropertyKey::PrivateIdentifier(_) => None,
        _ => {
            let key = key.to_expression();
            identifier_name(key).map(Cow::Borrowed).or_else(|| key_text(key, ctx, true))
        }
    }
}

impl Rule for NoSensitiveIndexeddb {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn should_run(&self, ctx: &ContextHost) -> bool {
        !(self.0.allow_in_tests && is_test_file(ctx.file_path(), ctx.cwd()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::CallExpression(call) = node.kind() else { return };
        let Some(callee) = Member::of(&call.callee) else { return };
        let Some(method) = callee.member_name(Some(ctx)) else { return };
        let argument = |index: usize| call.arguments.get(index).and_then(Argument::as_expression);
        let check_argument = |index| {
            if let Some(name) = argument(index).and_then(|name| key_text(name, ctx, true)) {
                self.check(&name, call.span, ctx);
            }
        };
        if method == "createObjectStore" {
            check_argument(0);
            return;
        }
        if method != "add" && method != "put" {
            return;
        }
        // The `idb` package takes the store name first: `database.put(store, value, key)`
        let via_wrapper = is_idb_database(callee.object, ctx);
        if !via_wrapper && !is_object_store(callee.object, ctx, 3) {
            return;
        }
        if via_wrapper {
            check_argument(0);
        }
        check_argument(if via_wrapper { 2 } else { 1 });
        let data = argument(usize::from(via_wrapper)).map(Expression::without_parentheses);
        let Some(Expression::ObjectExpression(object)) = data else { return };
        for property in &object.properties {
            let key = match property {
                ObjectPropertyKind::ObjectProperty(property) => &property.key,
                ObjectPropertyKind::MethodProperty(property) => &property.key,
                ObjectPropertyKind::SpreadProperty(_) => continue,
            };
            if let Some(name) = property_name(key, ctx) {
                self.check(&name, call.span, ctx);
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoSensitiveIndexeddb>();
}
