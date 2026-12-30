use std::borrow::Cow;

use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;
use smallvec::SmallVec;

use cow_utils::CowUtils;
use oxc_ast::{AstKind, ast::*};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};
use oxc_syntax::node::NodeId;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        browser_security_a::{
            Member, MemberKey, declared_variable, element_at, es_parent, fold_to_array, identifier,
            is_test_file, object_key_name, resolve_initializer, static_string,
        },
        js_text::{js_text, js_trim},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoMissingSecurityHeaders(Box<Config>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Security headers that a response must set.
    required_headers: Vec<String>,
    /// Report nothing in test files.
    ignore_in_tests: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            required_headers: [
                "Content-Security-Policy",
                "X-Frame-Options",
                "X-Content-Type-Options",
            ]
            .map(String::from)
            .to_vec(),
            ignore_in_tests: true,
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires the security headers on a response that sets headers.
    ///
    /// ### Why is this bad?
    ///
    /// Without them the browser allows framing, content sniffing and scripts from anywhere.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// res.setHeader("Content-Type", "text/html");
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// res.setHeader("Content-Security-Policy", "default-src 'self'");
    /// res.setHeader("X-Frame-Options", "DENY");
    /// res.setHeader("X-Content-Type-Options", "nosniff");
    /// ```
    NoMissingSecurityHeaders,
    browser_security,
    restriction,
    config = Config,
    version = "1.100.0",
    short_description = "Require security headers in HTTP responses.",
);

impl Rule for NoMissingSecurityHeaders {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        if self.0.ignore_in_tests && is_test_file(ctx) {
            return;
        }
        // One report for each function, at its first header
        let mut judged = FxHashSet::default();
        for node in ctx.nodes().iter() {
            match node.kind() {
                AstKind::CallExpression(call) => {
                    if let Some(block) = write_head_headers(call) {
                        if let Some(headers) = object_header_names(block) {
                            self.check_block(ctx, call.span, &headers);
                        }
                        continue;
                    }
                    if !self.is_header_set(ctx, call) {
                        continue;
                    }
                    let scope = enclosing_function(ctx, node.id());
                    if judged.insert(scope) {
                        let missing = self.missing_in_function(ctx, scope);
                        report(ctx, call.span, &missing);
                    }
                }
                AstKind::ObjectProperty(property) => {
                    if let Some(headers) = declared_headers(ctx, node.id(), property) {
                        self.check_block(ctx, property.span, &headers);
                    }
                }
                _ => {}
            }
        }
    }
}

fn report(ctx: &LintContext<'_>, span: Span, missing: &[&str]) {
    if missing.is_empty() {
        return;
    }
    let headers = missing.join(", ");
    ctx.diagnostic(
        OxcDiagnostic::warn(format!(
            "🔒 CWE-693 OWASP:A05-Injection CVSS:7.5 | Missing security headers: {headers} | HIGH\n   Fix: Set security headers: Content-Security-Policy, X-Frame-Options, X-Content-Type-Options | https://owasp.org/www-project-secure-headers/"
        ))
        .with_label(span),
    );
}

/// Headers written together, as a list or an object.
struct HeaderBlock<'a> {
    names: Vec<Cow<'a, str>>,
    content_type: Option<&'a Expression<'a>>,
}

/// The name that a call sets a header under.
enum HeaderName {
    Known(String),
    /// Decided at run time.
    Dynamic,
}

/// Headers whose response is no document, so they ask for no protection.
fn is_non_document_header(name: &str) -> bool {
    matches!(
        name,
        "set-cookie"
            | "cache-control"
            | "location"
            | "content-disposition"
            | "etag"
            | "last-modified"
            | "expires"
            | "vary"
    )
}

fn is_response_header(name: &str) -> bool {
    matches!(
        name,
        "content-security-policy"
            | "content-security-policy-report-only"
            | "x-frame-options"
            | "x-content-type-options"
            | "x-xss-protection"
            | "strict-transport-security"
            | "referrer-policy"
            | "permissions-policy"
            | "feature-policy"
            | "cross-origin-opener-policy"
            | "cross-origin-embedder-policy"
            | "cross-origin-resource-policy"
            | "x-permitted-cross-domain-policies"
            | "x-dns-prefetch-control"
            | "x-download-options"
            | "origin-agent-cluster"
            | "report-to"
            | "reporting-endpoints"
            | "clear-site-data"
            | "access-control-allow-origin"
            | "access-control-allow-credentials"
            | "access-control-allow-methods"
            | "access-control-allow-headers"
            | "access-control-expose-headers"
            | "access-control-max-age"
            | "timing-allow-origin"
            | "content-type"
            | "content-length"
            | "content-encoding"
            | "content-language"
            | "content-disposition"
            | "content-range"
            | "cache-control"
            | "pragma"
            | "expires"
            | "etag"
            | "last-modified"
            | "age"
            | "vary"
            | "location"
            | "set-cookie"
            | "server"
            | "retry-after"
            | "link"
            | "accept-ranges"
            | "transfer-encoding"
            | "www-authenticate"
    )
}

/// Whether the content type is one that a browser renders.
fn is_document_type(content_type: &str) -> bool {
    let media_type = js_trim(content_type.split(';').next().unwrap_or_default());
    matches!(
        media_type.cow_to_lowercase().as_ref(),
        "text/html" | "application/xhtml+xml" | "image/svg+xml"
    )
}

/// A string through constants and constant tables. Templates do not count.
fn written_string<'a>(
    ctx: &LintContext<'a>,
    expression: &'a Expression<'a>,
    seen: &mut SmallVec<NodeId, 8>,
) -> Option<String> {
    let expression = expression.without_parentheses();
    if seen.contains(&expression.node_id()) {
        return None;
    }
    seen.push(expression.node_id());
    match expression {
        Expression::StringLiteral(literal) => Some(js_text(literal.value).into_owned()),
        Expression::Identifier(name) => written_string(ctx, resolve_initializer(ctx, name)?, seen),
        _ => {
            let member = Member::of(expression)?;
            let MemberKey::Computed(index) = member.key else { return None };
            let element = element_at(fold_to_array(ctx, member.object, seen)?, index)?;
            written_string(ctx, element, seen)
        }
    }
}

/// The strings that the callers of a function pass for the parameter that names the header.
/// Empty as soon as one caller cannot be read.
fn parameter_literals<'a>(ctx: &LintContext<'a>, argument: &'a Expression<'a>) -> Vec<String> {
    let Some(name) = identifier(argument) else { return Vec::new() };
    let scoping = ctx.scoping();
    let Some(symbol) = scoping.get_reference(name.reference_id()).symbol_id() else {
        return Vec::new();
    };
    let declaration = ctx.nodes().get_node(scoping.symbol_declaration(symbol));
    let AstKind::FormalParameter(parameter) = declaration.kind() else { return Vec::new() };
    let list = ctx.nodes().parent_node(declaration.id());
    let AstKind::FormalParameters(parameters) = list.kind() else { return Vec::new() };
    let function = ctx.nodes().parent_node(list.id());

    // ESTree has `this` as a parameter, and only a plain name has a position to look up
    let is_plain = parameter.initializer.is_none()
        && parameter.accessibility.is_none()
        && !parameter.readonly
        && !parameter.r#override
        && matches!(parameter.pattern, BindingPattern::BindingIdentifier(_));
    let this = matches!(function.kind(), AstKind::Function(it) if it.this_param.is_some());
    let position = parameters
        .items
        .iter()
        .position(|item| item.node_id() == declaration.id())
        .filter(|_| is_plain)
        .map(|index| index + usize::from(this));

    // The variables that the function, or the declarator holding it, declares
    let mut declared: SmallVec<_, 4> = SmallVec::new();
    let owner = es_parent(ctx, function.id());
    if let AstKind::VariableDeclarator(declarator) = owner.kind() {
        let identifiers = declarator.id.get_binding_identifiers();
        declared.extend(identifiers.into_iter().map(|id| declared_variable(ctx, owner.id(), id)));
    } else {
        let list = match function.kind() {
            AstKind::Function(it) => {
                declared.extend(it.id.iter().map(|id| declared_variable(ctx, function.id(), id)));
                &it.params
            }
            AstKind::ArrowFunctionExpression(it) => &it.params,
            _ => return Vec::new(),
        };
        let patterns = list
            .items
            .iter()
            .map(|item| &item.pattern)
            .chain(list.rest.iter().map(|rest| &rest.rest.argument));
        for pattern in patterns {
            let identifiers = pattern.get_binding_identifiers();
            declared.extend(
                identifiers.into_iter().map(|id| declared_variable(ctx, list.node_id(), id)),
            );
        }
    }

    let mut names: Vec<String> = Vec::new();
    for variable in declared {
        for node_id in variable.reference_nodes(ctx) {
            let arguments = match es_parent(ctx, node_id).kind() {
                AstKind::CallExpression(call)
                    if call.callee.without_parentheses().node_id() == node_id =>
                {
                    &call.arguments
                }
                AstKind::NewExpression(new)
                    if new.callee.without_parentheses().node_id() == node_id =>
                {
                    &new.arguments
                }
                _ => continue,
            };
            let Some(value) = position
                .and_then(|position| arguments.get(position))
                .and_then(Argument::as_expression)
                .and_then(|passed| written_string(ctx, passed, &mut SmallVec::new()))
            else {
                return Vec::new();
            };
            if !names.contains(&value) {
                names.push(value);
            }
        }
    }
    names
}

/// The header that `receiver.method(name, …)` sets.
fn header_name<'a>(ctx: &LintContext<'a>, call: &'a CallExpression<'a>) -> Option<HeaderName> {
    let argument = call.arguments.first()?;
    let Some(argument) = argument.as_expression() else { return Some(HeaderName::Dynamic) };
    if let Some(name) = written_string(ctx, argument, &mut SmallVec::new()) {
        return Some(HeaderName::Known(name));
    }
    let mut passed = parameter_literals(ctx, argument.without_parentheses());
    Some(match passed.pop() {
        Some(name) if passed.is_empty() => HeaderName::Known(name),
        _ => HeaderName::Dynamic,
    })
}

impl NoMissingSecurityHeaders {
    fn is_required(&self, name: &str) -> bool {
        self.0.required_headers.iter().any(|header| header.cow_to_lowercase() == name)
    }

    /// `setHeader` and `header` always count, `set` only with a name that is a header's.
    fn is_header_set<'a>(&self, ctx: &LintContext<'a>, call: &'a CallExpression<'a>) -> bool {
        let Some(method) = Member::of(&call.callee).and_then(|callee| callee.property_name())
        else {
            return false;
        };
        match method.as_ref() {
            "setHeader" | "header" => true,
            "set" => matches!(header_name(ctx, call), Some(HeaderName::Known(name)) if {
                let name = name.cow_to_lowercase();
                is_response_header(&name) || self.is_required(&name)
            }),
            _ => false,
        }
    }

    /// The required headers that no call in the function sets.
    fn missing_in_function(&self, ctx: &LintContext<'_>, function: NodeId) -> Vec<&str> {
        let span = ctx.nodes().kind(function).span();
        let mut set: FxHashSet<String> = FxHashSet::default();
        let mut is_opaque = false;
        let mut content_type = None;
        for node in ctx.nodes().iter() {
            let AstKind::CallExpression(call) = node.kind() else { continue };
            if !span.contains_inclusive(call.span) || !self.is_header_set(ctx, call) {
                continue;
            }
            match header_name(ctx, call) {
                Some(HeaderName::Dynamic) => is_opaque = true,
                Some(HeaderName::Known(name)) => {
                    let name = name.cow_to_lowercase().into_owned();
                    if name == "content-type" {
                        content_type = call
                            .arguments
                            .get(1)
                            .and_then(Argument::as_expression)
                            .and_then(|value| written_string(ctx, value, &mut SmallVec::new()));
                    }
                    set.insert(name);
                }
                None => {}
            }
        }
        if is_opaque
            || (!set.is_empty() && set.iter().all(|name| is_non_document_header(name)))
            || content_type.is_some_and(|value| !is_document_type(&value))
        {
            return Vec::new();
        }
        self.missing(|header| set.contains(header))
    }

    fn missing(&self, is_present: impl Fn(&str) -> bool) -> Vec<&str> {
        self.0
            .required_headers
            .iter()
            .filter(|header| !is_present(&header.cow_to_lowercase()))
            .map(String::as_str)
            .collect()
    }

    /// Judges headers that are written as one block.
    fn check_block<'a>(&self, ctx: &LintContext<'a>, span: Span, headers: &HeaderBlock<'a>) {
        let present: FxHashSet<String> =
            headers.names.iter().map(|name| name.cow_to_lowercase().into_owned()).collect();
        if present.iter().all(|name| is_non_document_header(name)) {
            return;
        }
        let content_type =
            headers.content_type.and_then(|value| written_string(ctx, value, &mut SmallVec::new()));
        if content_type.is_some_and(|value| !is_document_type(&value)) {
            return;
        }
        report(ctx, span, &self.missing(|header| present.contains(header)));
    }
}

/// The innermost function around the node, or the program.
fn enclosing_function(ctx: &LintContext<'_>, node_id: NodeId) -> NodeId {
    let mut current = node_id;
    loop {
        let node = ctx.nodes().get_node(current);
        if matches!(
            node.kind(),
            AstKind::Function(_) | AstKind::ArrowFunctionExpression(_) | AstKind::Program(_)
        ) {
            return current;
        }
        current = ctx.nodes().parent_node(current).id();
    }
}

/// The object that `res.writeHead(200, { … })` gets.
fn write_head_headers<'a>(call: &'a CallExpression<'a>) -> Option<&'a ObjectExpression<'a>> {
    let callee = Member::of(&call.callee)?;
    if !callee.is_named_one_of(&["writeHead"]) {
        return None;
    }
    call.arguments.iter().filter_map(Argument::as_expression).find_map(|argument| {
        match argument.without_parentheses() {
            Expression::ObjectExpression(object) => Some(&**object),
            _ => None,
        }
    })
}

/// The names of an object's keys, or `None` if some header cannot be known.
fn object_header_names<'a>(object: &'a ObjectExpression<'a>) -> Option<HeaderBlock<'a>> {
    let mut block = HeaderBlock { names: Vec::new(), content_type: None };
    for property in &object.properties {
        let (key, value) = match property {
            ObjectPropertyKind::ObjectProperty(property) => (&property.key, Some(&property.value)),
            ObjectPropertyKind::MethodProperty(property) => (&property.key, None),
            ObjectPropertyKind::SpreadProperty(_) => return None,
        };
        let name = match key {
            PropertyKey::StaticIdentifier(name) => Some(Cow::Borrowed(name.name.as_str())),
            PropertyKey::StaticStringLiteral(name) => Some(js_text(name.value)),
            PropertyKey::StaticNumericLiteral(_)
            | PropertyKey::StaticBigIntLiteral(_)
            | PropertyKey::PrivateIdentifier(_) => None,
            computed => match computed.as_expression().and_then(static_string) {
                Some(name) => Some(name),
                None => return None,
            },
        };
        let Some(name) = name else { continue };
        if name.cow_to_lowercase() == "content-type" {
            block.content_type = value;
        }
        block.names.push(name);
    }
    Some(block)
}

/// The value of the property that has this key.
fn property_value<'a>(
    object: &'a ObjectExpression<'a>,
    key: &str,
) -> Option<Option<&'a Expression<'a>>> {
    object.properties.iter().find_map(|property| match property {
        ObjectPropertyKind::ObjectProperty(property) => object_key_name(&property.key)
            .is_some_and(|name| name == key)
            .then_some(Some(&property.value)),
        ObjectPropertyKind::MethodProperty(property) => {
            object_key_name(&property.key).is_some_and(|name| name == key).then_some(None)
        }
        ObjectPropertyKind::SpreadProperty(_) => None,
    })
}

/// The headers of `headers: …`, as Next.js lists them or a `Response` takes them.
fn declared_headers<'a>(
    ctx: &LintContext<'a>,
    node_id: NodeId,
    property: &'a ObjectProperty<'a>,
) -> Option<HeaderBlock<'a>> {
    if object_key_name(&property.key)? != "headers" {
        return None;
    }
    match property.value.without_parentheses() {
        Expression::ArrayExpression(array) => {
            let mut block = HeaderBlock { names: Vec::new(), content_type: None };
            for element in &array.elements {
                let Some(Expression::ObjectExpression(entry)) =
                    element.as_expression().map(Expression::without_parentheses)
                else {
                    continue;
                };
                for field in &entry.properties {
                    let ObjectPropertyKind::ObjectProperty(field) = field else { continue };
                    if object_key_name(&field.key).is_none_or(|name| name != "key") {
                        continue;
                    }
                    let Some(name) = static_string(&field.value) else { continue };
                    if name.cow_to_lowercase() == "content-type" {
                        block.content_type = property_value(entry, "value").flatten();
                    }
                    block.names.push(name);
                }
            }
            Some(block)
        }
        Expression::ObjectExpression(headers) => {
            let parent = es_parent(ctx, node_id);
            let AstKind::ObjectExpression(init) = parent.kind() else { return None };
            is_response_init(ctx, parent.id(), init).then(|| object_header_names(headers))?
        }
        _ => None,
    }
}

/// Whether the object configures a response.
fn is_response_init<'a>(
    ctx: &LintContext<'a>,
    node_id: NodeId,
    init: &'a ObjectExpression<'a>,
) -> bool {
    if property_value(init, "status").is_some() || property_value(init, "statusText").is_some() {
        return true;
    }
    let callee = match es_parent(ctx, node_id).kind() {
        AstKind::NewExpression(new) => &new.callee,
        AstKind::CallExpression(call) => &call.callee,
        _ => return false,
    };
    if let Some(name) = identifier(callee) {
        return name.name == "Response";
    }
    Member::of(callee).is_some_and(|member| {
        identifier(member.object)
            .is_some_and(|object| matches!(object.name.as_str(), "Response" | "NextResponse"))
            && member.is_named_one_of(&["json", "next", "redirect", "rewrite", "error"])
    })
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoMissingSecurityHeaders>();
}
