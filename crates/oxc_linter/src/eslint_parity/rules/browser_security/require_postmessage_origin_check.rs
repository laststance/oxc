use lazy_regex::{Lazy, Regex, lazy_regex};
use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::*};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};
use oxc_syntax::{node::NodeId, symbol::SymbolId};

use crate::{
    context::LintContext,
    eslint_parity::utils::browser_security_a::{
        Member, MemberKey, es_parent, identifier, is_anchored_regexp_test, is_test_file,
        object_key_name, resolve_initializer, static_string, variable_of,
    },
    rule::{DefaultRuleConfig, Rule},
};

const MESSAGE: &str = "🔒 CWE-346 OWASP:A01-Broken CVSS:7.5 | postMessage listener lacks origin check. Malicious sites can send messages that will be processed. | HIGH\n   Fix: Add origin validation: if (event.origin !== 'https://trusted-domain.com') return; | https://developer.mozilla.org/en-US/docs/Web/API/Window/postMessage#security_concerns";

/// The key of the global object, which no name can spell.
const GLOBAL_KEY: &str = "<global>";

/// A handler whose text shows that it compares the origin.
static ORIGIN_CHECK: Lazy<Regex> = lazy_regex!(
    r"origin[\t\n\x0B\x0C\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}]*[!=]==?|(?i-u:checkOrigin|validateOrigin|isAllowedOrigin|trustedOrigins|allowedOrigins)"
);
static WORKER_ENTRY: Lazy<Regex> =
    lazy_regex!(r"(?:^|[/\\])worker\.[cm]?[jt]sx?$|\.worker\.[cm]?[jt]sx?$");

#[derive(Debug, Default, Clone, Deserialize)]
pub struct RequirePostmessageOriginCheck(Config);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Report nothing in test files.
    allow_in_tests: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a `message` listener to check where the message came from.
    ///
    /// ### Why is this bad?
    ///
    /// Any page that holds a reference to the window can send it a message.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// window.addEventListener("message", (event) => {
    ///   handle(event.data);
    /// });
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// window.addEventListener("message", (event) => {
    ///   if (event.origin !== "https://app.example.com") return;
    ///   handle(event.data);
    /// });
    /// ```
    RequirePostmessageOriginCheck,
    browser_security,
    restriction,
    config = Config,
    version = "1.100.0",
    short_description = "Require an origin check in `message` listeners.",
);

impl Rule for RequirePostmessageOriginCheck {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        if self.0.allow_in_tests && is_test_file(ctx) {
            return;
        }
        let mut file = File::default();
        // A worker file has no window, so its global listener gets no foreign messages
        if WORKER_ENTRY.is_match(&ctx.file_path().to_string_lossy()) {
            file.non_window.insert(GLOBAL_KEY.to_string());
        }
        for node in ctx.nodes().iter() {
            match node.kind() {
                AstKind::PropertyDefinition(property)
                    if property.r#type == PropertyDefinitionType::PropertyDefinition =>
                {
                    let type_name = annotated_type_name(property.type_annotation.as_deref());
                    file.remember(field_key(property), type_name);
                }
                AstKind::VariableDeclarator(declarator) => {
                    if let BindingPattern::BindingIdentifier(name) = &declarator.id {
                        let type_name = annotated_type_name(declarator.type_annotation.as_deref());
                        file.remember(Some(name.name.to_string()), type_name);
                    }
                }
                AstKind::NewExpression(new) => file.constructed(ctx, node.id(), new),
                AstKind::CallExpression(call) => file.call(ctx, call),
                AstKind::AssignmentExpression(assignment) => file.assignment(ctx, assignment),
                _ => {}
            }
        }
        file.report(ctx);
    }
}

/// A listener without an origin check.
struct Unverified {
    handler: Span,
    receiver: Option<String>,
    binding: Option<SymbolId>,
}

/// What one file says about its listeners. It is judged once the whole file was seen.
#[derive(Default)]
struct File {
    unverified: Vec<Unverified>,
    /// Keys of receivers that are no window, such as a `WebSocket`.
    non_window: FxHashSet<String>,
    service_worker_scopes: FxHashSet<SymbolId>,
    /// Calls that test `event.origin` against an exact pattern or a list.
    origin_tests: Vec<Span>,
}

impl File {
    fn remember(&mut self, key: Option<String>, type_name: Option<&str>) {
        if let (Some(key), Some(type_name)) = (key, type_name)
            && is_non_window_type(type_name)
        {
            self.non_window.insert(key);
        }
    }

    fn constructed<'a>(&mut self, ctx: &LintContext<'a>, node_id: NodeId, new: &NewExpression<'a>) {
        let Expression::Identifier(callee) = new.callee.without_parentheses() else { return };
        let key = match es_parent(ctx, node_id).kind() {
            AstKind::VariableDeclarator(declarator) => match &declarator.id {
                BindingPattern::BindingIdentifier(name) => Some(name.name.to_string()),
                _ => None,
            },
            AstKind::AssignmentExpression(assignment) => match &assignment.left {
                AssignmentTarget::AssignmentTargetIdentifier(name) => Some(name.name.to_string()),
                left => Member::of_target(left).and_then(|member| member_key(&member)),
            },
            AstKind::PropertyDefinition(property)
                if property.r#type == PropertyDefinitionType::PropertyDefinition =>
            {
                field_key(property)
            }
            _ => None,
        };
        self.remember(key, Some(callee.name.as_str()));
    }

    fn call<'a>(&mut self, ctx: &LintContext<'a>, call: &'a CallExpression<'a>) {
        let argument = |index: usize| {
            call.arguments
                .get(index)
                .and_then(Argument::as_expression)
                .map(Expression::without_parentheses)
        };
        let member = Member::of(&call.callee);
        if call.arguments.len() == 1
            && argument(0)
                .and_then(Member::of)
                .is_some_and(|read| read.is_named_one_of(&["origin"]))
            && (is_anchored_regexp_test(ctx, call)
                || member.is_some_and(|callee| {
                    callee.is_named_one_of(&["includes", "has"])
                        && is_membership_receiver(ctx, callee.object)
                }))
        {
            self.origin_tests.push(call.span);
        }

        let event = argument(0).and_then(static_string);
        let event = event.as_deref();
        let (receiver, binding) = if let Some(callee) = member {
            if !callee.is_named_one_of(&["addEventListener"]) {
                return;
            }
            let key = global_aware_key(ctx, callee.object);
            let binding = identifier(callee.object).and_then(|object| declared_symbol(ctx, object));
            if event.is_some_and(is_service_worker_event) {
                if key.as_deref() == Some(GLOBAL_KEY) {
                    self.non_window.insert(GLOBAL_KEY.to_string());
                } else if let Some(binding) = binding
                    && !aliases_window(ctx, callee.object)
                {
                    self.service_worker_scopes.insert(binding);
                }
            }
            if event != Some("message") || is_never_a_window(ctx, callee.object) {
                return;
            }
            (key, binding)
        } else {
            if identifier(&call.callee).is_none_or(|callee| callee.name != "addEventListener") {
                return;
            }
            if event.is_some_and(is_service_worker_event) {
                self.non_window.insert(GLOBAL_KEY.to_string());
            }
            if event != Some("message") {
                return;
            }
            (Some(GLOBAL_KEY.to_string()), None)
        };
        if let Some(handler) = argument(1) {
            self.listen(ctx, handler, receiver, binding);
        }
    }

    fn assignment<'a>(&mut self, ctx: &LintContext<'a>, assignment: &'a AssignmentExpression<'a>) {
        let receiver = match &assignment.left {
            AssignmentTarget::AssignmentTargetIdentifier(name) if name.name == "onmessage" => {
                Some(GLOBAL_KEY.to_string())
            }
            left => {
                let Some(target) = Member::of_target(left) else { return };
                let on_global = target.is_named_one_of(&["onmessage"])
                    && identifier(target.object).is_some_and(|object| {
                        matches!(object.name.as_str(), "window" | "self" | "globalThis")
                    });
                if !on_global {
                    return;
                }
                global_aware_key(ctx, target.object)
            }
        };
        self.listen(ctx, assignment.right.without_parentheses(), receiver, None);
    }

    /// Notes the handler if it is a function that never looks at the origin.
    fn listen(
        &mut self,
        ctx: &LintContext<'_>,
        handler: &Expression<'_>,
        receiver: Option<String>,
        binding: Option<SymbolId>,
    ) {
        if matches!(
            handler,
            Expression::FunctionExpression(_) | Expression::ArrowFunctionExpression(_)
        ) && !ORIGIN_CHECK.is_match(ctx.source_range(handler.span()))
        {
            self.unverified.push(Unverified { handler: handler.span(), receiver, binding });
        }
    }

    fn report(&self, ctx: &LintContext<'_>) {
        for Unverified { handler, receiver, binding } in &self.unverified {
            if receiver.as_ref().is_some_and(|receiver| self.non_window.contains(receiver))
                || binding.is_some_and(|binding| self.service_worker_scopes.contains(&binding))
                || self.origin_tests.iter().any(|test| handler.contains_inclusive(*test))
            {
                continue;
            }
            ctx.diagnostic(OxcDiagnostic::warn(MESSAGE).with_label(*handler));
        }
    }
}

fn is_non_window_type(name: &str) -> bool {
    matches!(
        name,
        "WebSocket"
            | "EventSource"
            | "Worker"
            | "SharedWorker"
            | "BroadcastChannel"
            | "MessagePort"
            | "MessageChannel"
    )
}

fn is_service_worker_event(name: &str) -> bool {
    matches!(
        name,
        "install"
            | "activate"
            | "fetch"
            | "push"
            | "pushsubscriptionchange"
            | "sync"
            | "notificationclick"
            | "notificationclose"
    )
}

/// `navigator.serviceWorker` and `new WebSocket(…)` cannot receive a window's messages.
fn is_never_a_window<'a>(ctx: &LintContext<'a>, receiver: &'a Expression<'a>) -> bool {
    let is_service_worker = Member::of(receiver).is_some_and(|member| {
        member.is_named_one_of(&["serviceWorker"])
            && identifier(member.object).is_some_and(|object| {
                object.name == "navigator" && declared_symbol(ctx, object).is_none()
            })
    });
    is_service_worker
        || matches!(receiver, Expression::NewExpression(new)
            if identifier(&new.callee).is_some_and(|callee| is_non_window_type(&callee.name)))
}

/// The variable behind a name, unless it is a global that no code declares.
fn declared_symbol(
    ctx: &LintContext<'_>,
    identifier: &IdentifierReference<'_>,
) -> Option<SymbolId> {
    variable_of(ctx, identifier)
        .filter(|variable| !variable.definitions(ctx).is_empty())
        .and_then(|variable| variable.symbol())
}

fn aliases_window<'a>(ctx: &LintContext<'a>, expression: &'a Expression<'a>) -> bool {
    identifier(expression)
        .and_then(|name| resolve_initializer(ctx, name))
        .and_then(identifier)
        .is_some_and(|init| init.name == "window")
}

/// `name`, `this.name` or `object.name`.
fn member_key(member: &Member<'_>) -> Option<String> {
    let name = match member.key {
        MemberKey::Private(name) => format!("#{name}"),
        _ => member.property_name()?.into_owned(),
    };
    match member.object {
        Expression::ThisExpression(_) => Some(format!("this.{name}")),
        Expression::Identifier(object) => Some(format!("{}.{name}", object.name)),
        _ => None,
    }
}

fn global_aware_key<'a>(ctx: &LintContext<'a>, expression: &'a Expression<'a>) -> Option<String> {
    match expression.without_parentheses() {
        Expression::Identifier(name) => Some(
            if matches!(name.name.as_str(), "self" | "globalThis")
                && declared_symbol(ctx, name).is_none()
            {
                GLOBAL_KEY.to_string()
            } else {
                name.name.to_string()
            },
        ),
        other => Member::of(other).and_then(|member| member_key(&member)),
    }
}

/// Whether `receiver.includes(origin)` asks a list and not a text.
fn is_membership_receiver<'a>(ctx: &LintContext<'a>, receiver: &'a Expression<'a>) -> bool {
    if static_string(receiver).is_some() {
        return false;
    }
    identifier(receiver)
        .is_none_or(|name| resolve_initializer(ctx, name).and_then(static_string).is_none())
}

fn field_key(property: &PropertyDefinition<'_>) -> Option<String> {
    if let PropertyKey::PrivateIdentifier(name) = &property.key {
        return Some(format!("this.#{}", name.name));
    }
    object_key_name(&property.key).map(|name| format!("this.{name}"))
}

/// The name of a type annotation that is a plain reference.
fn annotated_type_name<'a>(annotation: Option<&'a TSTypeAnnotation<'a>>) -> Option<&'a str> {
    let TSType::TSTypeReference(reference) = &annotation?.type_annotation else { return None };
    match &reference.type_name {
        TSTypeName::IdentifierReference(name) => Some(name.name.as_str()),
        _ => None,
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<RequirePostmessageOriginCheck>();
}
