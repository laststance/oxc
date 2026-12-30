use std::cell::OnceCell;

use lazy_regex::{Lazy, Regex, lazy_regex};
use schemars::JsonSchema;
use serde::Deserialize;
use smallvec::SmallVec;

use cow_utils::CowUtils;
use oxc_ast::{AstKind, ast::*};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;
use oxc_syntax::node::NodeId;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        browser_security_a::{
            Definition, Member, MemberKey, argument_is, es_parent, find_variable, identifier,
            is_test_file, object_key_name, resolve_initializer, resolve_module_binding, scope_of,
            table_element, variable_of,
        },
        js_text::{js_text, literal_value},
    },
    rule::{DefaultRuleConfig, Rule},
};

const MESSAGE: &str = "🔒 CWE-1021 OWASP:A05-Injection CVSS:6.5 | HTML response without Content-Security-Policy header | MEDIUM\n   Fix: Use helmet.contentSecurityPolicy() or set CSP header manually | https://cwe.mitre.org/data/definitions/1021.html";

const CSP_HEADER: &str = "content-security-policy";

static HELMET_MODULE: Lazy<Regex> = lazy_regex!(r"^helmet(/|$)");

#[derive(Debug, Default, Clone, Deserialize)]
pub struct RequireCspHeaders(Box<Config>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Names of response objects, so that `res.render` counts as sending HTML.
    response_receivers: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self { response_receivers: ["res", "response", "reply"].map(String::from).to_vec() }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a Content Security Policy in a file that sends an HTML response.
    ///
    /// ### Why is this bad?
    ///
    /// Without the header, script that gets into the page runs with no limit.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// res.send("<html><body>Hello</body></html>");
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// res.setHeader("Content-Security-Policy", "default-src 'self'");
    /// res.send("<html><body>Hello</body></html>");
    /// ```
    RequireCspHeaders,
    browser_security,
    restriction,
    config = Config,
    version = "1.100.0",
    short_description = "Require a Content Security Policy for HTML responses.",
);

impl Rule for RequireCspHeaders {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        if is_test_file(ctx) {
            return;
        }
        // Looked for once, and only in a file that sends a document
        let has_policy = OnceCell::new();
        let file_has_policy = || {
            *has_policy
                .get_or_init(|| ctx.nodes().iter().any(|node| establishes_policy(ctx, node.id())))
        };
        for node in ctx.nodes().iter() {
            let AstKind::CallExpression(call) = node.kind() else { continue };
            if self.sends_document(ctx, call) && !file_has_policy() {
                ctx.diagnostic(OxcDiagnostic::warn(MESSAGE).with_label(call.span));
            }
        }
    }
}

impl RequireCspHeaders {
    /// Whether the call answers a request with HTML.
    fn sends_document<'a>(&self, ctx: &LintContext<'a>, call: &'a CallExpression<'a>) -> bool {
        let Some(callee) = Member::of(&call.callee) else { return false };
        let method = match callee.key {
            MemberKey::Identifier(name) | MemberKey::Private(name) => name.to_string(),
            MemberKey::Computed(key) => {
                let Some(name) = fold_string(ctx, key, &mut SmallVec::new()) else { return false };
                name
            }
        };
        let first = call.arguments.first().and_then(Argument::as_expression);
        match method.as_str() {
            "sendFile" => first.is_some_and(|file| names_document_file(ctx, file)),
            "send" | "end" | "write" => first.is_some_and(|body| may_hold_document(ctx, body)),
            "render" => self.is_response(ctx, &callee),
            _ => false,
        }
    }

    /// Whether `receiver.render` is a response's, not a template engine's.
    fn is_response<'a>(&self, ctx: &LintContext<'a>, callee: &Member<'a>) -> bool {
        let receiver = match identifier(callee.object) {
            // A name that was declared with a value here is no request handler's parameter
            Some(name) if resolve_initializer(ctx, name).is_some() => return false,
            Some(name) => name.name.as_str().into(),
            None => {
                let Some(name) =
                    Member::of(callee.object).and_then(|member| member.property_name())
                else {
                    return false;
                };
                name
            }
        };
        let receiver = receiver.cow_to_lowercase();
        self.0.response_receivers.iter().any(|known| known.cow_to_lowercase() == receiver.as_ref())
    }
}

/// The text of a value as far as the code spells it, through constants, tables and local
/// functions.
///
/// @param `seen` - Nodes already followed, which stops cycles.
fn fold_string<'a>(
    ctx: &LintContext<'a>,
    expression: &'a Expression<'a>,
    seen: &mut SmallVec<NodeId, 8>,
) -> Option<String> {
    let expression = expression.without_parentheses();
    let follow = |next: NodeId, seen: &mut SmallVec<NodeId, 8>| {
        let is_new = !seen.contains(&next);
        if is_new {
            seen.push(next);
        }
        is_new
    };
    match expression {
        Expression::StringLiteral(literal) => Some(js_text(literal.value).into_owned()),
        Expression::TemplateLiteral(template) => {
            let raw: Vec<_> =
                template.quasis.iter().map(|quasi| quasi.value.raw.as_str()).collect();
            Some(raw.join(" "))
        }
        Expression::Identifier(name) => {
            let init = resolve_initializer(ctx, name)?;
            if !follow(init.node_id(), seen) {
                return None;
            }
            fold_string(ctx, init, seen)
        }
        Expression::CallExpression(call) => {
            let function = local_function(ctx, identifier(&call.callee)?)?;
            if !follow(function, seen) {
                return None;
            }
            returned_string(ctx, function, seen)
        }
        _ => {
            let element = table_element(ctx, expression, seen)?;
            fold_string(ctx, element, seen)
        }
    }
}

/// The function of this file that a name calls.
fn local_function<'a>(ctx: &LintContext<'a>, callee: &IdentifierReference<'a>) -> Option<NodeId> {
    let definitions = variable_of(ctx, callee)?.definitions(ctx);
    match definitions.as_slice() {
        [Definition::Function(function)] => Some(function.node_id()),
        [Definition::Variable(declarator)] => match declarator.init.as_ref()?.without_parentheses()
        {
            Expression::ArrowFunctionExpression(arrow) => Some(arrow.node_id()),
            Expression::FunctionExpression(function) => Some(function.node_id()),
            _ => None,
        },
        _ => None,
    }
}

/// What the function may return: every `return` in it, also in functions inside it.
fn returned_string(
    ctx: &LintContext<'_>,
    function: NodeId,
    seen: &mut SmallVec<NodeId, 8>,
) -> Option<String> {
    let kind = ctx.nodes().kind(function);
    if let AstKind::ArrowFunctionExpression(arrow) = kind
        && let Some(body) = arrow.get_expression()
    {
        return fold_string(ctx, body, seen);
    }
    let span = kind.span();
    let mut parts = Vec::new();
    for node in ctx.nodes().iter() {
        if let AstKind::ReturnStatement(statement) = node.kind()
            && span.contains_inclusive(statement.span)
            && let Some(argument) = &statement.argument
        {
            parts.extend(fold_string(ctx, argument, seen));
        }
    }
    (!parts.is_empty()).then(|| parts.join(" "))
}

fn is_html(text: &str) -> bool {
    let text = text.cow_to_lowercase();
    text.contains("<!doctype") || text.contains("<html")
}

/// Whether the body is HTML, or a variable that HTML is written into.
fn may_hold_document<'a>(ctx: &LintContext<'a>, body: &'a Expression<'a>) -> bool {
    let body = body.without_parentheses();
    if fold_string(ctx, body, &mut SmallVec::new()).is_some_and(|text| is_html(&text)) {
        return true;
    }
    let Expression::Identifier(name) = body else { return false };
    // The binding that the name refers to, which is not always the one a lookup by name finds
    let scoping = ctx.scoping();
    let variable = match scoping.get_reference(name.reference_id()).symbol_id() {
        Some(symbol) => find_variable(ctx, scoping.symbol_scope_id(symbol), name.name.as_str()),
        None => variable_of(ctx, name),
    };
    variable.is_some_and(|variable| {
        variable.writes(ctx).into_iter().filter_map(|write| write.expression).any(|written| {
            fold_string(ctx, written, &mut SmallVec::new()).is_some_and(|text| is_html(&text))
        })
    })
}

/// Whether the value given to `sendFile` names an `.html` file.
fn names_document_file<'a>(ctx: &LintContext<'a>, file: &'a Expression<'a>) -> bool {
    let is_document = |expression: &'a Expression<'a>| {
        fold_string(ctx, expression, &mut SmallVec::new()).is_some_and(|name| {
            let extension = &name[name.rfind('.').unwrap_or(name.len())..];
            extension.eq_ignore_ascii_case(".html") || extension.eq_ignore_ascii_case(".htm")
        })
    };
    if is_document(file) {
        return true;
    }
    // `path.join(root, "index.html")`
    matches!(file.without_parentheses(), Expression::CallExpression(call)
        if call.arguments.iter().filter_map(Argument::as_expression).any(is_document))
}

/// Whether the node sets up a policy: `helmet()`, the header's name, or a `<meta>` for it.
fn establishes_policy(ctx: &LintContext<'_>, node_id: NodeId) -> bool {
    match ctx.nodes().kind(node_id) {
        AstKind::CallExpression(call) => {
            let Some(binding) = resolve_module_binding(ctx, &call.callee, scope_of(ctx, node_id))
            else {
                return false;
            };
            HELMET_MODULE.is_match(&binding.module)
                && (binding.path.last().is_some_and(|last| last == "contentSecurityPolicy")
                    || (binding.path.is_empty() && !disables_policy(call)))
        }
        AstKind::StringLiteral(literal) => {
            literal_value(literal, ctx).cow_to_lowercase() == CSP_HEADER
                && is_header_name_position(ctx, node_id)
        }
        AstKind::JSXAttribute(attribute) => {
            matches!(&attribute.name, JSXAttributeName::Identifier(name)
                if name.name == "httpEquiv" || name.name == "http-equiv")
                && matches!(&attribute.value, Some(JSXAttributeValue::StringLiteral(value))
                    if literal_value(value, ctx).cow_to_lowercase() == CSP_HEADER)
        }
        _ => false,
    }
}

/// `helmet({ contentSecurityPolicy: false })`
fn disables_policy(call: &CallExpression<'_>) -> bool {
    let Some(Expression::ObjectExpression(options)) = call
        .arguments
        .first()
        .and_then(Argument::as_expression)
        .map(Expression::without_parentheses)
    else {
        return false;
    };
    options.properties.iter().any(|property| {
        matches!(property, ObjectPropertyKind::ObjectProperty(property)
            if object_key_name(&property.key).is_some_and(|name| name == "contentSecurityPolicy")
                && matches!(property.value.without_parentheses(),
                    Expression::BooleanLiteral(value) if !value.value))
    })
}

/// Whether a string stands where the name of a header goes.
fn is_header_name_position(ctx: &LintContext<'_>, node_id: NodeId) -> bool {
    let is_key = |key: &PropertyKey<'_>| {
        let is_node = match key {
            PropertyKey::StaticStringLiteral(literal) => literal.node_id() == node_id,
            _ => key
                .as_expression()
                .is_some_and(|key| key.without_parentheses().node_id() == node_id),
        };
        is_node || object_key_name(key).is_some_and(|name| name == "key")
    };
    match es_parent(ctx, node_id).kind() {
        AstKind::CallExpression(call) => {
            argument_is(&call.arguments, 0, node_id)
                && Member::of(&call.callee).is_some_and(|callee| {
                    callee.is_named_one_of(&["setHeader", "writeHead", "header", "set"])
                })
        }
        AstKind::ObjectProperty(property) => is_key(&property.key),
        AstKind::ObjectMethodProperty(property) => is_key(&property.key),
        AstKind::BindingProperty(property) => is_key(&property.key),
        AstKind::AssignmentTargetPropertyProperty(property) => is_key(&property.name),
        _ => false,
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<RequireCspHeaders>();
}
