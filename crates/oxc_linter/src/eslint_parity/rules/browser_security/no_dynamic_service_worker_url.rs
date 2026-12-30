use serde::Deserialize;

use oxc_ast::{AstKind, ast::*};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::ScopeId;

use crate::{
    context::LintContext,
    eslint_parity::utils::browser_security_a::{
        Definition, Member, SkipTests, identifier, is_static_expression, is_test_file, scope_of,
        variable_of,
    },
    rule::{DefaultRuleConfig, Rule},
};

const MESSAGE: &str = "🔒 CWE-829 OWASP:A08-Data CVSS:8.1 | Using dynamic URL for service worker registration. A compromised URL could give attacker persistent control over the page. | HIGH\n   Fix: Use a static, hardcoded path for service worker registration. | https://developer.mozilla.org/en-US/docs/Web/API/ServiceWorkerContainer/register";

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoDynamicServiceWorkerUrl(SkipTests);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a service worker to be registered with a URL that is written in the code.
    ///
    /// ### Why is this bad?
    ///
    /// Whoever controls the URL installs a worker that sits between the page and the network.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// navigator.serviceWorker.register(workerUrl);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// navigator.serviceWorker.register("/service-worker.js");
    /// ```
    NoDynamicServiceWorkerUrl,
    browser_security,
    restriction,
    config = SkipTests,
    version = "1.100.0",
    short_description = "Disallow a dynamic URL in service worker registration.",
);

impl Rule for NoDynamicServiceWorkerUrl {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<SkipTests>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        if self.0.allow_in_tests && is_test_file(ctx) {
            return;
        }
        for node in ctx.nodes().iter() {
            let AstKind::CallExpression(call) = node.kind() else { continue };
            let Some(callee) = Member::of(&call.callee) else { continue };
            if !callee.is_named_one_of(&["register"]) || !is_container(ctx, callee.object, 0) {
                continue;
            }
            let Some(url) = call.arguments.first() else { continue };
            let scope = scope_of(ctx, node.id());
            if url.as_expression().is_some_and(|url| {
                is_static_expression(ctx, url, scope) || is_static_url_object(ctx, url, scope)
            }) {
                continue;
            }
            ctx.diagnostic(OxcDiagnostic::warn(MESSAGE).with_label(call.span));
        }
    }
}

/// `navigator`, or `window.navigator` and its other spellings.
fn is_navigator<'a>(expression: &'a Expression<'a>) -> bool {
    if let Some(name) = identifier(expression) {
        return name.name == "navigator";
    }
    Member::of(expression).is_some_and(|member| {
        identifier(member.object)
            .is_some_and(|object| matches!(object.name.as_str(), "window" | "self" | "globalThis"))
            && member.is_named_one_of(&["navigator"])
    })
}

/// Whether the value is `navigator.serviceWorker`, directly or through a variable.
///
/// @param `hops` - Variables followed so far, which stops `const a = b, b = a`.
fn is_container<'a>(ctx: &LintContext<'a>, expression: &'a Expression<'a>, hops: u8) -> bool {
    if let Some(member) = Member::of(expression)
        && member.is_named_one_of(&["serviceWorker"])
    {
        return is_navigator(member.object);
    }
    let Some(name) = identifier(expression) else { return false };
    let Some(variable) = variable_of(ctx, name) else { return false };
    let definitions = variable.definitions(ctx);
    let [Definition::Variable(declarator)] = definitions.as_slice() else { return false };
    if variable.writes(ctx).len() > 1 {
        return false;
    }
    let Some(init) = &declarator.init else { return false };
    match &declarator.id {
        BindingPattern::BindingIdentifier(_) => hops < 32 && is_container(ctx, init, hops + 1),
        BindingPattern::ObjectPattern(pattern) => {
            let picked = pattern.properties.iter().any(|property| {
                matches!(&property.key, PropertyKey::StaticIdentifier(key)
                    if key.name == "serviceWorker")
                    && matches!(&property.value, BindingPattern::BindingIdentifier(value)
                        if value.name == name.name)
            });
            picked && is_navigator(init)
        }
        _ => false,
    }
}

/// `new URL("./worker.js", import.meta.url)`
fn is_static_url_object<'a>(
    ctx: &LintContext<'a>,
    expression: &'a Expression<'a>,
    scope: ScopeId,
) -> bool {
    let Expression::NewExpression(new) = expression.without_parentheses() else { return false };
    if identifier(&new.callee).is_none_or(|callee| callee.name != "URL") {
        return false;
    }
    !new.arguments.is_empty()
        && new.arguments.iter().take(2).all(|argument| {
            argument
                .as_expression()
                .is_some_and(|argument| is_static_expression(ctx, argument, scope))
        })
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoDynamicServiceWorkerUrl>();
}
