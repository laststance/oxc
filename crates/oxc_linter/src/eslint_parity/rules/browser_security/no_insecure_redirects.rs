use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{Argument, AssignmentTarget, Expression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_str::CompactStr;

use crate::{
    AstNode,
    context::{ContextHost, LintContext},
    eslint_parity::{
        source_code::is_whitespace,
        utils::{
            browser_security_b::{Member, is_test_file},
            browser_security_b_navigation::{
                Seen, is_guarded_destination, is_location_member, is_location_target,
                is_steerable_url_value, proves_safe_destination, static_key,
            },
        },
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoInsecureRedirects(Box<Config>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Skips test files.
    ignore_in_tests: bool,
    /// Redirect target domains treated as safe. The original accepts it and does not read it.
    allowed_domains: Vec<CompactStr>,
}

impl Default for Config {
    fn default() -> Self {
        Self { ignore_in_tests: true, allowed_domains: vec![] }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports a redirect to a URL that someone else can choose.
    ///
    /// ### Why is this bad?
    ///
    /// A crafted link sends the user to the attacker's site from a page they trust.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// response.redirect(req.query.next);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// response.redirect("/home");
    /// ```
    NoInsecureRedirects,
    browser_security,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow open redirects.",
);

/// The code of an expression without white space, so two spellings of one object match.
fn squashed(span: Span, ctx: &LintContext<'_>) -> String {
    ctx.source_range(span).chars().filter(|char| !is_whitespace(*char)).collect()
}

/// Whether the target is the `href` of the object being navigated, which only reloads.
fn is_self_reload(target: &Expression<'_>, location: Span, ctx: &LintContext<'_>) -> bool {
    Member::of(target).is_some_and(|member| {
        member.is_named_one_of(&["href"])
            && squashed(member.object.span(), ctx) == squashed(location, ctx)
    })
}

/// Reports the navigation at `span` if its target is open to a stranger and unchecked.
fn check<'a>(node_id: NodeId, span: Span, target: &'a Expression<'a>, ctx: &LintContext<'a>) {
    let semantic = ctx.semantic();
    if !is_steerable_url_value(target, semantic, &mut Seen::default())
        || is_guarded_destination(node_id, target, semantic, |test| {
            proves_safe_destination(test, semantic)
        })
    {
        return;
    }
    ctx.diagnostic(
        OxcDiagnostic::warn("🔒 CWE-601 OWASP:A01-Broken CVSS:6.1 | Unvalidated redirect detected - user-controlled URL | HIGH\n   Fix: Whitelist allowed domains or validate redirect target | https://owasp.org/www-community/vulnerabilities/Unvalidated_Redirects_and_Forwards")
            .with_label(span),
    );
}

impl Rule for NoInsecureRedirects {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn should_run(&self, ctx: &ContextHost) -> bool {
        !(self.0.ignore_in_tests && is_test_file(ctx.file_path()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::CallExpression(call) => {
                let Some(callee) = Member::of(&call.callee) else { return };
                let is_location_call = static_key(&callee)
                    .is_some_and(|method| method == "assign" || method == "replace")
                    && is_location_target(callee.object);
                if !callee.is_named_one_of(&["redirect"]) && !is_location_call {
                    return;
                }
                let Some(target) = call.arguments.first().and_then(Argument::as_expression) else {
                    return;
                };
                if !is_self_reload(target, callee.object.span(), ctx) {
                    check(node.id(), call.span, target, ctx);
                }
            }
            AstKind::AssignmentExpression(assignment) => {
                if let AssignmentTarget::AssignmentTargetIdentifier(identifier) = &assignment.left {
                    // A local `location` is just a variable
                    let is_global = identifier.name == "location"
                        && ctx.scoping().find_binding(node.scope_id(), identifier.name).is_none();
                    if !is_global {
                        return;
                    }
                } else {
                    let Some(member) = Member::of_target(&assignment.left) else { return };
                    let is_navigation = (is_location_member(&member)
                        && matches!(member.object, Expression::Identifier(_)))
                        || (static_key(&member).is_some_and(|key| key == "href")
                            && is_location_target(member.object));
                    if !is_navigation
                        || is_self_reload(&assignment.right, member.object.span(), ctx)
                    {
                        return;
                    }
                }
                check(node.id(), assignment.span, &assignment.right, ctx);
            }
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoInsecureRedirects>();
}
