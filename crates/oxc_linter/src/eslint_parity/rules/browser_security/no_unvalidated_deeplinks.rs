use std::borrow::Cow;

use rustc_hash::FxHashSet;

use oxc_ast::{
    AstKind,
    ast::{
        Argument, BindingPattern, CallExpression, ChainElement, Expression, IdentifierReference,
        ObjectPattern,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::{NodeId, SymbolId};
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        browser_security_b::{
            Member, estree_ancestors, find_variable, identifier_name, is_module_binding, key_name,
            parameter_function, resolve_initializer,
        },
        browser_security_b_navigation::{
            Seen, identity_argument_index, is_guarded_destination, is_steerable_call_value,
            is_steerable_member_value, is_steerable_url_value, proves_safe_destination,
        },
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUnvalidatedDeeplinks;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a check before the app opens or navigates to a URL that arrived as a deep link.
    ///
    /// ### Why is this bad?
    ///
    /// Any app or web page can send a deep link, so it can lead the user anywhere.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// Linking.addEventListener("url", ({ url }) => navigation.navigate(url));
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// Linking.addEventListener("url", () => navigation.navigate("Home"));
    /// ```
    NoUnvalidatedDeeplinks,
    browser_security,
    correctness,
    version = "1.100.0",
    short_description = "Require validation of deep link URLs.",
);

/// Which value of a deep link a parameter receives.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ParameterKind {
    /// The event of `addEventListener("url", …)`.
    Event,
    /// The URL of `getInitialURL().then(…)`.
    Url,
}

/// The dotted path of a member access, with variables replaced by what they hold.
fn member_path<'a>(
    expression: &'a Expression<'a>,
    depth: u8,
    ctx: &LintContext<'a>,
) -> Option<Vec<Cow<'a, str>>> {
    if depth > 4 {
        return None;
    }
    let mut parts = Vec::new();
    let mut current = expression.without_parentheses();
    while let Some(member) = Member::of(current) {
        if let Some(name) = member.property_name() {
            parts.push(name);
        }
        current = member.object;
    }
    let Expression::Identifier(identifier) = current else { return None };
    parts.reverse();
    let base = resolve_initializer(identifier, ctx.semantic())
        .and_then(|init| member_path(init, depth + 1, ctx))
        .unwrap_or_else(|| vec![Cow::Borrowed(identifier.name.as_str())]);
    Some(base.into_iter().chain(parts).collect())
}

/// Whether the value comes from `route.params`, which a deep link fills.
fn is_route_parameter<'a>(expression: &'a Expression<'a>, ctx: &LintContext<'a>) -> bool {
    member_path(expression, 0, ctx).is_some_and(|path| has_route_params(&path))
}

/// Whether the path reads something under `route.params` or `routes.params`.
fn has_route_params(path: &[Cow<'_, str>]) -> bool {
    path.windows(3).any(|w| (w[0] == "route" || w[0] == "routes") && w[1] == "params")
}

/// Whether the call is `Linking.method(…)` from React Native or Expo.
fn is_linking_call<'a>(call: &'a CallExpression<'a>, method: &str, ctx: &LintContext<'a>) -> bool {
    let Some(callee) = Member::of(&call.callee) else { return false };
    let semantic = ctx.semantic();
    callee.property_name().is_some_and(|name| name == method)
        && (is_module_binding(&call.callee, semantic, "react-native", &["Linking", method])
            || is_module_binding(&call.callee, semantic, "expo-linking", &[method])
            || identifier_name(callee.object) == Some("Linking"))
}

fn is_linking_expression<'a>(
    expression: &'a Expression<'a>,
    method: &str,
    ctx: &LintContext<'a>,
) -> bool {
    matches!(expression.without_parentheses(), Expression::CallExpression(call)
        if is_linking_call(call, method, ctx))
}

/// What the function receives, if it is passed to a deep link API.
fn kind_of_function(function: NodeId, ctx: &LintContext<'_>) -> Option<ParameterKind> {
    let AstKind::CallExpression(call) = estree_ancestors(function, ctx.semantic()).next()? else {
        return None;
    };
    let first = call.arguments.first().and_then(Argument::as_expression);
    if is_linking_call(call, "addEventListener", ctx)
        && matches!(first.map(Expression::without_parentheses),
            Some(Expression::StringLiteral(event)) if event.value.as_str() == Some("url"))
    {
        return Some(ParameterKind::Event);
    }
    let callee = Member::of(&call.callee)?;
    (callee.is_named_one_of(&["then"])
        && is_linking_expression(callee.object, "getInitialURL", ctx))
    .then_some(ParameterKind::Url)
}

/// The variable of this name, if it is declared once.
fn single_variable(identifier: &IdentifierReference<'_>, ctx: &LintContext<'_>) -> Option<SymbolId> {
    let symbol_id = find_variable(identifier, ctx.semantic())?;
    ctx.scoping().symbol_redeclarations(symbol_id).is_empty().then_some(symbol_id)
}

fn parameter_kind(
    identifier: &IdentifierReference<'_>,
    ctx: &LintContext<'_>,
) -> Option<ParameterKind> {
    let symbol_id = single_variable(identifier, ctx)?;
    kind_of_function(parameter_function(symbol_id, ctx.semantic())?, ctx)
}

/// Whether the pattern takes `symbol_id` from a property named `url`.
fn takes_url(pattern: &ObjectPattern<'_>, symbol_id: SymbolId) -> bool {
    pattern.properties.iter().any(|property| {
        let value = match &property.value {
            BindingPattern::AssignmentPattern(assignment) => &assignment.left,
            value => value,
        };
        matches!(value, BindingPattern::BindingIdentifier(name) if name.symbol_id() == symbol_id)
            && key_name(&property.key).is_some_and(|key| key == "url")
    })
}

/// `({ url }) => …` as a listener, or `const { url } = event` inside one.
fn is_destructured_event_url(
    identifier: &IdentifierReference<'_>,
    ctx: &LintContext<'_>,
) -> bool {
    let Some(symbol_id) = single_variable(identifier, ctx) else { return false };
    if let Some(function) = parameter_function(symbol_id, ctx.semantic()) {
        let (parameters, has_this) = match ctx.nodes().kind(function) {
            AstKind::Function(function) => (&function.params, function.this_param.is_some()),
            AstKind::ArrowFunctionExpression(arrow) => (&arrow.params, false),
            _ => return false,
        };
        let is_first = !has_this
            && parameters.items.first().is_some_and(|first| {
                first.initializer.is_none()
                    && matches!(&first.pattern, BindingPattern::ObjectPattern(pattern)
                        if takes_url(pattern, symbol_id))
            });
        return is_first && kind_of_function(function, ctx) == Some(ParameterKind::Event);
    }
    let declaration = ctx.nodes().kind(ctx.scoping().symbol_declaration(symbol_id));
    let AstKind::VariableDeclarator(declarator) = declaration else { return false };
    let BindingPattern::ObjectPattern(pattern) = &declarator.id else { return false };
    takes_url(pattern, symbol_id)
        && matches!(
            declarator.init.as_ref().map(Expression::without_parentheses),
            Some(Expression::Identifier(event))
                if parameter_kind(event, ctx) == Some(ParameterKind::Event)
        )
}

/// Whether the expression is `event.url` of a listener.
fn is_event_url(member: &Member<'_>, ctx: &LintContext<'_>) -> bool {
    matches!(member.object, Expression::Identifier(event)
        if parameter_kind(event, ctx) == Some(ParameterKind::Event))
}

/// `isDeepLinkSteerable`: whether a deep link chooses this URL.
fn is_deep_link<'a>(
    expression: &'a Expression<'a>,
    seen: &mut FxHashSet<Span>,
    ctx: &LintContext<'a>,
) -> bool {
    let expression = expression.without_parentheses();
    // The original overflows its stack on a cycle of variables
    if !seen.insert(expression.span()) {
        return false;
    }
    let semantic = ctx.semantic();
    if let Expression::ChainExpression(chain) = expression {
        // The original reads what the chain holds as it reads any other node
        return match &chain.expression {
            ChainElement::CallExpression(call) => {
                is_steerable_call_value(call, semantic, &mut Seen::default())
                    || is_deep_link_call(call, seen, ctx)
            }
            ChainElement::TSNonNullExpression(inner) => {
                is_steerable_url_value(&inner.expression, semantic, &mut Seen::default())
            }
            element => Member::of_chain(element).is_some_and(|member| {
                is_steerable_member_value(&member, semantic, &mut Seen::default())
                    || is_route_member(&member, ctx)
                    || (member.is_named_one_of(&["url"]) && is_event_url(&member, ctx))
            }),
        };
    }
    if is_steerable_url_value(expression, semantic, &mut Seen::default())
        || is_route_parameter(expression, ctx)
    {
        return true;
    }
    match expression {
        Expression::CallExpression(call) => is_deep_link_call(call, seen, ctx),
        Expression::AwaitExpression(awaited) => {
            is_linking_expression(&awaited.argument, "getInitialURL", ctx)
        }
        Expression::Identifier(identifier) => {
            parameter_kind(identifier, ctx) == Some(ParameterKind::Url)
                || is_destructured_event_url(identifier, ctx)
                || resolve_initializer(identifier, semantic)
                    .is_some_and(|init| is_deep_link(init, seen, ctx))
        }
        expression => Member::of(expression).is_some_and(|member| {
            member.is_named_one_of(&["url"]) && is_event_url(&member, ctx)
        }),
    }
}

/// A local function that hands its argument back passes the link on.
fn is_deep_link_call<'a>(
    call: &'a CallExpression<'a>,
    seen: &mut FxHashSet<Span>,
    ctx: &LintContext<'a>,
) -> bool {
    identity_argument_index(call, ctx.semantic())
        .and_then(|index| call.arguments.get(index))
        .and_then(Argument::as_expression)
        .is_some_and(|argument| is_deep_link(argument, seen, ctx))
}

/// [`is_route_parameter`] for a member inside an optional chain.
fn is_route_member<'a>(member: &Member<'a>, ctx: &LintContext<'a>) -> bool {
    let Some(mut path) = member_path(member.object, 0, ctx) else { return false };
    path.extend(member.property_name());
    has_route_params(&path)
}

/// Whether a deep link chooses where `navigate` goes.
fn is_navigate_target<'a>(expression: &'a Expression<'a>, ctx: &LintContext<'a>) -> bool {
    let expression = expression.without_parentheses();
    if is_steerable_url_value(expression, ctx.semantic(), &mut Seen::default()) {
        return true;
    }
    if let Some(member) = Member::of(expression) {
        return member.is_named_one_of(&["url"]) && is_event_url(&member, ctx);
    }
    matches!(expression, Expression::Identifier(identifier)
        if parameter_kind(identifier, ctx) == Some(ParameterKind::Url)
            || is_destructured_event_url(identifier, ctx))
}

impl Rule for NoUnvalidatedDeeplinks {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::CallExpression(call) = node.kind() else { return };
        let Some(url) = call.arguments.first().and_then(Argument::as_expression) else { return };
        let opens = is_linking_call(call, "openURL", ctx)
            && is_deep_link(url, &mut FxHashSet::default(), ctx);
        let navigates = Member::of(&call.callee)
            .is_some_and(|callee| callee.is_named_one_of(&["navigate"]))
            && is_navigate_target(url, ctx);
        let semantic = ctx.semantic();
        if !(opens || navigates)
            || is_guarded_destination(node.id(), url, semantic, |test| {
                proves_safe_destination(test, semantic)
            })
        {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn("🔒 CWE-939 OWASP:A01-Broken CVSS:6.5 | Deep link URL used without validation - potential open redirect | HIGH\n   Fix: Validate deep link URLs against a whitelist before navigation | https://cwe.mitre.org/data/definitions/939.html")
                .with_label(call.span()),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnvalidatedDeeplinks>();
}
