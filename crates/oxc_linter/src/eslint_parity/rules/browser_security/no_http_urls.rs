use std::borrow::Cow;

use lazy_regex::{Lazy, Regex, lazy_regex};
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::*};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;
use oxc_syntax::node::NodeId;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        browser_security::{
            Member, argument_is, es_parent, is_test_file, key_name, template_element_span,
        },
        browser_security_scope::references,
        browser_security_urls::{
            is_in_scheme_prefix_table, is_protocol_inspection, is_request_call_site_url,
            is_reserved_example_url, is_subresource_position, is_trustworthy_local_url,
            url_hostname,
        },
        js_text::{js_text, literal_value},
    },
    rule::{DefaultRuleConfig, Rule},
};

static AUTHORITY: Lazy<Regex> = lazy_regex!(r"^(?i-u:http)://[^/?#]");

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoHttpUrls(Box<Config>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Hosts that may use HTTP.
    allowed_hosts: Vec<String>,
    /// Ports on which HTTP is allowed.
    allowed_ports: Vec<f64>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            allowed_hosts: ["localhost", "127.0.0.1"].map(String::from).to_vec(),
            allowed_ports: Vec::new(),
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `http://` URLs written in the code.
    ///
    /// ### Why is this bad?
    ///
    /// Anyone on the network can read and change what travels over plain HTTP.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const api = "http://api.acme.io";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const api = "https://api.acme.io";
    /// ```
    NoHttpUrls,
    browser_security,
    restriction,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow hardcoded `http://` URLs.",
);

impl Rule for NoHttpUrls {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        if is_test_file(ctx.file_path(), ctx.cwd()) {
            return;
        }
        for node in ctx.nodes().iter() {
            match node.kind() {
                AstKind::StringLiteral(literal) => {
                    let value = literal_value(literal, ctx);
                    self.check(ctx, node.id(), literal.span, &value);
                }
                AstKind::TemplateElement(element) => {
                    let value = element
                        .value
                        .cooked
                        .map_or_else(|| Cow::Borrowed(element.value.raw.as_str()), js_text);
                    self.check(ctx, node.id(), template_element_span(element), &value);
                }
                _ => {}
            }
        }
    }
}

impl NoHttpUrls {
    fn check(&self, ctx: &LintContext<'_>, node_id: NodeId, span: Span, value: &str) {
        // Every report needs a host after `http://`, which is cheap to look at first
        if !AUTHORITY.is_match(value) {
            return;
        }
        let declared_as = declaration_name(ctx, node_id);
        if declared_as.as_deref().is_some_and(|name| {
            name == "xmlns"
                || name.starts_with("xmlns:")
                || name.starts_with("xmlnsX")
                || name == "$schema"
                || name == "$id"
        }) || url_hostname(value).is_some_and(|host| is_namespace_authority(&host))
            || is_namespace_argument(ctx, node_id)
            || is_trustworthy_local_url(value)
            || is_protocol_inspection(node_id, true, ctx)
            || is_in_scheme_prefix_table(node_id, ctx)
            || is_reserved_example_url(value)
            || is_discarded_url_base(ctx, node_id)
            || is_request_call_site_url(node_id, ctx)
            || is_subresource_position(node_id, ctx)
            || self.is_allowed(value)
        {
            return;
        }
        let Config { allowed_hosts, allowed_ports } = self.0.as_ref();
        let message = if allowed_hosts.is_empty() && allowed_ports.is_empty() {
            format!(
                "🔒 CWE-319 OWASP:A02-Cryptographic CVSS:7.5 | Hardcoded HTTP URL detected: \"{value}\" | HIGH [SOC2,PCI-DSS,HIPAA]\n   Fix: Use HTTPS instead: const url = \"https://...\" | https://cwe.mitre.org/data/definitions/319.html"
            )
        } else {
            format!(
                "⚠️ CWE-319 OWASP:A02-Cryptographic CVSS:5.3 | HTTP URL detected: \"{value}\" | MEDIUM\n   Fix: Use HTTPS or add to allowedHosts config | https://cwe.mitre.org/data/definitions/319.html"
            )
        };
        ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
    }

    /// Whether the config allows the host or the port of the URL.
    fn is_allowed(&self, value: &str) -> bool {
        let Config { allowed_hosts, allowed_ports } = self.0.as_ref();
        let Ok(url) = url::Url::parse(value) else {
            return allowed_hosts.iter().any(|host| value.contains(host.as_str()));
        };
        let host = url.host_str().unwrap_or_default();
        allowed_hosts.iter().any(|allowed| allowed == host)
            || url.port().is_some_and(|port| allowed_ports.contains(&f64::from(port)))
    }
}

/// The name of the attribute or property that the string is the value of.
fn declaration_name<'a>(ctx: &LintContext<'a>, node_id: NodeId) -> Option<Cow<'a, str>> {
    let mut value = node_id;
    let mut parent = es_parent(value, ctx);
    while matches!(parent.kind(), AstKind::TemplateLiteral(_)) {
        value = parent.id();
        parent = es_parent(value, ctx);
    }
    let is_value =
        |expression: &Expression<'a>| expression.without_parentheses().node_id() == value;
    match parent.kind() {
        AstKind::JSXAttribute(attribute) => Some(match &attribute.name {
            JSXAttributeName::Identifier(name) => Cow::Borrowed(name.name.as_str()),
            JSXAttributeName::NamespacedName(name) => {
                Cow::Owned(format!("{}:{}", name.namespace.name, name.name.name))
            }
        }),
        AstKind::ObjectProperty(property) if is_value(&property.value) => key_name(&property.key),
        AstKind::PropertyDefinition(property)
            if property.r#type == PropertyDefinitionType::PropertyDefinition
                && property.value.as_ref().is_some_and(is_value) =>
        {
            key_name(&property.key)
        }
        _ => None,
    }
}

/// Hosts whose URLs name an XML namespace and are never fetched.
fn is_namespace_authority(host: &str) -> bool {
    matches!(
        host,
        "www.w3.org"
            | "schemas.xmlsoap.org"
            | "schemas.openid.net"
            | "schemas.microsoft.com"
            | "schemas.android.com"
            | "purl.org"
            | "ns.adobe.com"
            | "sodipodi.sourceforge.net"
            | "www.inkscape.org"
            | "xml.apache.org"
            | "xmlns.com"
            | "docbook.org"
            | "java.sun.com"
            | "www.opengis.net"
            | "iptc.org"
    )
}

/// Whether the node is the first argument of a namespace-aware DOM method.
fn is_argument_of_namespace_method(ctx: &LintContext<'_>, node_id: NodeId) -> bool {
    let AstKind::CallExpression(call) = es_parent(node_id, ctx).kind() else { return false };
    argument_is(&call.arguments, 0, node_id)
        && Member::of(&call.callee).is_some_and(|callee| {
            callee.is_named_one_of(&[
                "createElementNS",
                "createAttributeNS",
                "createDocument",
                "getElementsByTagNameNS",
                "getAttributeNS",
                "getAttributeNodeNS",
                "hasAttributeNS",
                "removeAttributeNS",
                "setAttributeNS",
                "isDefaultNamespace",
                "lookupPrefix",
            ])
        })
}

/// `rules/no-http-urls/namespace-argument.js`: the URI is a namespace, here or wherever the
/// constant is read.
fn is_namespace_argument(ctx: &LintContext<'_>, node_id: NodeId) -> bool {
    let mut value = node_id;
    while matches!(es_parent(value, ctx).kind(), AstKind::TemplateLiteral(_)) {
        value = es_parent(value, ctx).id();
    }
    if is_argument_of_namespace_method(ctx, value) {
        return true;
    }
    let AstKind::VariableDeclarator(declarator) = es_parent(value, ctx).kind() else {
        return false;
    };
    if !matches!(declarator.id, BindingPattern::BindingIdentifier(_)) {
        return false;
    }
    if declarator.init.as_ref().is_none_or(|init| init.without_parentheses().node_id() != value) {
        return false;
    }
    let scopes = ctx.scope_manager();
    let mut reads = scopes
        .declared_variables(declarator.node_id())
        .iter()
        .flat_map(|variable| references(&scopes.variables[*variable], ctx))
        .filter(|reference| !reference.is_init)
        .peekable();
    reads.peek().is_some()
        && reads.all(|reference| {
            reference.is_read && is_argument_of_namespace_method(ctx, reference.identifier.node)
        })
}

/// `const { pathname } = new URL(path, "http://…")` throws the base away.
fn is_discarded_url_base(ctx: &LintContext<'_>, node_id: NodeId) -> bool {
    let parent = es_parent(node_id, ctx);
    let AstKind::NewExpression(new) = parent.kind() else { return false };
    let is_url = matches!(new.callee.without_parentheses(), Expression::Identifier(callee)
        if callee.name == "URL");
    if !is_url || !argument_is(&new.arguments, 1, node_id) {
        return false;
    }
    let AstKind::VariableDeclarator(declarator) = es_parent(parent.id(), ctx).kind() else {
        return false;
    };
    let BindingPattern::ObjectPattern(pattern) = &declarator.id else { return false };
    declarator.init.as_ref().is_some_and(|init| init.without_parentheses().node_id() == parent.id())
        && pattern.rest.is_none()
        && pattern.properties.iter().all(|property| {
            matches!(&property.key, PropertyKey::StaticIdentifier(key)
                if matches!(key.name.as_str(), "pathname" | "search" | "searchParams" | "hash"))
        })
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoHttpUrls>();
}
