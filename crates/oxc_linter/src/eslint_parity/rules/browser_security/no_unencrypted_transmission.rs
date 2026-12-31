use std::collections::BTreeMap;

use cow_utils::CowUtils;
use lazy_regex::{Lazy, Regex, lazy_regex};
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::{
        source_code::is_whitespace,
        utils::{
            browser_security::{is_test_file, template_element_span},
            browser_security_urls::{
                is_in_scheme_prefix_table, is_loopback_host, is_non_transmitting_url,
                is_protocol_inspection,
            },
            ecma_regex::{EcmaRegex, escape_pattern},
            js_text::literal_value,
        },
    },
    rule::{DefaultRuleConfig, Rule},
};

const SUGGESTION: &str = "ℹ️ Use secure protocol | LOW\n   Fix: Replace http:// with https:// | https://developer.mozilla.org/en-US/docs/Web/Security/Transport_Layer_Security";

const DEFAULT_INSECURE_PROTOCOLS: [&str; 5] =
    ["ftp://", "tcp://", "mongodb://", "redis://", "mysql://"];

static WRITTEN_HOST: Lazy<Regex> = lazy_regex!(r"^[a-zA-Z][a-zA-Z0-9+.-]*://([^/?#:]*)");

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoUnencryptedTransmission(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// In test files, accept URLs whose host is this machine.
    allow_in_tests: bool,
    /// The protocols to report, in place of the usual ones.
    insecure_protocols: Vec<String>,
    /// Which protocol to name as the replacement of each.
    secure_alternatives: BTreeMap<String, String>,
    /// Regular expressions for source text to accept.
    ignore_patterns: Vec<String>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows URLs of protocols that send data without encryption.
    ///
    /// ### Why is this bad?
    ///
    /// Anyone on the network can read the data, including passwords in connection strings.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const url = "mongodb://db.acme.io/app";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const url = "mongodb+srv://db.acme.io/app";
    /// ```
    NoUnencryptedTransmission,
    browser_security,
    restriction,
    suggestion,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow protocols without encryption.",
);

impl Rule for NoUnencryptedTransmission {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        // Test files are not skipped, they only accept more hosts
        let in_test = self.0.allow_in_tests && is_test_file(ctx.file_path(), ctx.cwd());
        // An invalid pattern ignores nothing
        let ignored: Vec<_> = self
            .0
            .ignore_patterns
            .iter()
            .filter_map(|pattern| EcmaRegex::new(pattern, "i").ok())
            .collect();
        let is_ignored =
            |span: Span| ignored.iter().any(|pattern| pattern.is_match(ctx.source_range(span)));
        for node in ctx.nodes().iter() {
            match node.kind() {
                AstKind::StringLiteral(literal) => {
                    let value = literal_value(literal, ctx);
                    if is_protocol_inspection(node.id(), false, ctx)
                        || is_in_scheme_prefix_table(node.id(), ctx)
                        || is_namespace_uri(&value)
                        || is_non_transmitting_url(&value)
                        || (in_test && is_loopback_host(&value))
                        || is_ignored(literal.span)
                    {
                        continue;
                    }
                    self.check_literal(ctx, literal.span, &value);
                }
                AstKind::TemplateLiteral(template) => {
                    if in_test {
                        let written = template
                            .quasis
                            .first()
                            .and_then(|quasi| WRITTEN_HOST.captures(quasi.value.raw.as_str()));
                        let skipped = written.is_none_or(|written| {
                            written[1].is_empty() || is_loopback_host(&written[0])
                        });
                        if skipped {
                            continue;
                        }
                    }
                    if is_ignored(template.span) {
                        continue;
                    }
                    for quasi in &template.quasis {
                        let Some(protocol) = self.insecure_protocol(&quasi.value.raw) else {
                            continue;
                        };
                        let issue =
                            format!("using insecure protocol {protocol} in template literal");
                        let span = template_element_span(quasi);
                        ctx.diagnostic(self.diagnostic(protocol, &issue).with_label(span));
                    }
                }
                _ => {}
            }
        }
    }
}

impl NoUnencryptedTransmission {
    /// The configured protocol that the value starts with.
    fn insecure_protocol(&self, value: &str) -> Option<&str> {
        let value = value.trim_start_matches(is_whitespace);
        // The rule asks for every string of the file, and ASCII text needs no copy
        let starts = |protocol: &&str| {
            if value.is_ascii() && protocol.is_ascii() {
                let start = value.get(..protocol.len());
                return start.is_some_and(|start| start.eq_ignore_ascii_case(protocol));
            }
            value.cow_to_lowercase().starts_with(protocol.cow_to_lowercase().as_ref())
        };
        if self.0.insecure_protocols.is_empty() {
            DEFAULT_INSECURE_PROTOCOLS.into_iter().find(starts)
        } else {
            self.0.insecure_protocols.iter().map(String::as_str).find(starts)
        }
    }

    /// The replacement to name, which is a phrase when the protocol has none.
    fn secure_alternative(&self, protocol: &str) -> &str {
        let protocol = protocol.cow_to_lowercase();
        let configured = self.0.secure_alternatives.get(protocol.as_ref()).map(String::as_str);
        let alternative = configured.or_else(|| match protocol.as_ref() {
            "http://" => Some("https://"),
            "ws://" => Some("wss://"),
            "ftp://" => Some("ftps://"),
            "tcp://" => Some("tls://"),
            "mongodb://" => Some("mongodb+srv://"),
            "redis://" => Some("rediss://"),
            "mysql://" => Some("mysqls://"),
            _ => None,
        });
        // The original looks into a plain object, which also has these members
        let alternative = alternative.or_else(|| match protocol.as_ref() {
            "constructor" => Some("function Object() { [native code] }"),
            "__proto__" => Some("[object Object]"),
            _ => None,
        });
        alternative.filter(|alternative| !alternative.is_empty()).unwrap_or("secure protocol")
    }

    fn diagnostic(&self, protocol: &str, issue: &str) -> OxcDiagnostic {
        let secure = self.secure_alternative(protocol);
        OxcDiagnostic::warn(format!(
            "🔒 CWE-319 OWASP:A02-Security CVSS:7.5 | Unencrypted transmission detected: {issue} | HIGH\n   Fix: Use {secure} instead of {protocol} | https://cwe.mitre.org/data/definitions/319.html"
        ))
    }

    fn check_literal(&self, ctx: &LintContext<'_>, span: Span, value: &str) {
        let Some(protocol) = self.insecure_protocol(value) else { return };
        let issue = format!("using insecure protocol {protocol}");
        let diagnostic = self.diagnostic(protocol, &issue).with_label(span);
        let secure = self.secure_alternative(protocol);
        if secure == "secure protocol" {
            ctx.diagnostic(diagnostic);
            return;
        }
        // `constructor` hands `replace` the `Object` function, which gives back what matched
        let is_inherited_function = protocol.eq_ignore_ascii_case("constructor")
            && !self.0.secure_alternatives.contains_key("constructor");
        let replaced = if is_inherited_function {
            value.to_string()
        } else {
            replace_all(value, protocol, secure)
        };
        // `JSON.stringify`, so the suggestion always has double quotes
        let Ok(quoted) = serde_json::to_string(&replaced) else { return };
        ctx.diagnostic_with_suggestion(diagnostic, |fixer| {
            fixer.replace(span, quoted).with_message(SUGGESTION)
        });
    }
}

/// `value.replace(new RegExp(escaped, "gi"), replacement)`, with JavaScript's `$` patterns.
fn replace_all(value: &str, protocol: &str, replacement: &str) -> String {
    let Ok(pattern) = EcmaRegex::new(&escape_pattern(protocol), "i") else {
        return value.to_string();
    };
    let mut result = String::new();
    let mut at = 0;
    while let Some(found) = pattern.find(&value[at..]) {
        let (start, end) = (at + found.start, at + found.end);
        result.push_str(&value[at..start]);
        let mut chars = replacement.chars().peekable();
        while let Some(char) = chars.next() {
            let inserted = match (char, chars.peek()) {
                ('$', Some('$')) => "$",
                ('$', Some('&')) => &value[start..end],
                ('$', Some('`')) => &value[..start],
                ('$', Some('\'')) => &value[end..],
                _ => {
                    result.push(char);
                    continue;
                }
            };
            chars.next();
            result.push_str(inserted);
        }
        at = end;
        // An empty protocol matches in front of every character, and at the end
        if found.is_empty() {
            let Some(next) = value[at..].chars().next() else { return result };
            result.push(next);
            at += next.len_utf8();
        }
    }
    result.push_str(&value[at..]);
    result
}

fn is_namespace_uri(value: &str) -> bool {
    [
        "http://www.w3.org/",
        "http://schemas.xmlsoap.org/",
        "http://purl.org/",
        "http://xmlns.com/",
        "http://ns.adobe.com/",
        "http://sodipodi.sourceforge.net/",
        "http://www.inkscape.org/",
    ]
    .iter()
    .any(|prefix| value.starts_with(prefix))
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnencryptedTransmission>();
}
