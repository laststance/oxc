use rustc_hash::FxHashMap;

use oxc_ast::{
    AstKind,
    ast::{Expression, PropertyKey},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::{AssignmentOperator, UnaryOperator};

use crate::{
    context::{ContextHost, LintContext},
    eslint_parity::utils::{
        browser_security::{Member, is_test_file, key_name, static_string},
        estree_nodes::identifier_name,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoDisabledCertificateValidation;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows turning TLS certificate or hostname verification off.
    ///
    /// ### Why is this bad?
    ///
    /// Anyone on the network can then pose as the server.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// https.request({ rejectUnauthorized: false });
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// https.request({ rejectUnauthorized: true });
    /// ```
    NoDisabledCertificateValidation,
    browser_security,
    correctness,
    version = "1.100.0",
    short_description = "Disallow disabling certificate validation.",
);

fn report_disabled(span: Span, ctx: &LintContext<'_>) {
    ctx.diagnostic(
        OxcDiagnostic::warn("🔒 CWE-295 OWASP:A02-Security CVSS:7.4 | SSL/TLS certificate validation is disabled - man-in-the-middle attack possible | CRITICAL\n   Fix: Remove rejectUnauthorized: false or verify: false, fix certificate issues properly | https://cwe.mitre.org/data/definitions/295.html")
            .with_label(span),
    );
}

fn report_stub(span: Span, ctx: &LintContext<'_>) {
    ctx.diagnostic(
        OxcDiagnostic::warn("🔒 CWE-295 OWASP:A02-Security CVSS:7.4 | checkServerIdentity can never return an Error, so a certificate validly issued for ANY domain is accepted for this host — the exact MITM that hostname verification prevents. | CRITICAL\n   Fix: Delete the override, or delegate: const err = tls.checkServerIdentity(host, cert); if (err) return err; | https://cwe.mitre.org/data/definitions/295.html")
            .with_label(span),
    );
}

/// Whether the value cannot be the `Error` that rejects a certificate.
fn is_not_an_error(expression: &Expression<'_>) -> bool {
    let expression = expression.without_parentheses();
    match expression {
        Expression::Identifier(identifier) => identifier.name == "undefined",
        Expression::UnaryExpression(unary) => unary.operator == UnaryOperator::Void,
        _ => expression.is_literal() && !matches!(expression, Expression::TemplateLiteral(_)),
    }
}

/// A `checkServerIdentity` with a block body, which is judged after its body is read.
struct IdentityCheck {
    /// The property or assignment that holds the function.
    span: Span,
    implementation: NodeId,
    can_report_mismatch: bool,
}

/// The checks of a file, by the node that holds each.
#[derive(Default)]
struct IdentityChecks(FxHashMap<NodeId, IdentityCheck>);

impl IdentityChecks {
    /// Judges an arrow with an expression body at once, and keeps a block body for later.
    fn add(
        &mut self,
        holder: NodeId,
        span: Span,
        implementation: &Expression<'_>,
        ctx: &LintContext<'_>,
    ) {
        let implementation = match implementation.without_parentheses() {
            Expression::FunctionExpression(function) => function.node_id.get(),
            Expression::ArrowFunctionExpression(arrow) => {
                if let Some(body) = arrow.body.as_expression() {
                    if is_not_an_error(body) {
                        report_stub(span, ctx);
                    }
                    return;
                }
                arrow.node_id.get()
            }
            _ => return,
        };
        self.insert(holder, span, implementation);
    }

    fn insert(&mut self, holder: NodeId, span: Span, implementation: NodeId) {
        self.0.insert(holder, IdentityCheck { span, implementation, can_report_mismatch: false });
    }

    /// The nearest check around a node.
    fn around(&mut self, node_id: NodeId, ctx: &LintContext<'_>) -> Option<&mut IdentityCheck> {
        let holder =
            ctx.nodes().ancestor_ids(node_id).find(|ancestor| self.0.contains_key(ancestor))?;
        self.0.get_mut(&holder)
    }
}

/// Removes `as`, `!`, `<T>` and `satisfies` around an expression.
fn without_type_wrapper<'a>(mut expression: &'a Expression<'a>) -> &'a Expression<'a> {
    loop {
        expression = match expression.without_parentheses() {
            Expression::TSAsExpression(inner) => &inner.expression,
            Expression::TSNonNullExpression(inner) => &inner.expression,
            Expression::TSTypeAssertion(inner) => &inner.expression,
            Expression::TSSatisfiesExpression(inner) => &inner.expression,
            expression => return expression,
        };
    }
}

fn check_property_key<'a>(key: &'a PropertyKey<'a>, name: &str) -> bool {
    key_name(key).is_some_and(|key| key == name)
}

impl Rule for NoDisabledCertificateValidation {
    fn should_run(&self, ctx: &ContextHost) -> bool {
        !is_test_file(ctx.file_path(), ctx.cwd())
    }

    // One pass, because the body of a check decides about the node above it
    fn run_once(&self, ctx: &LintContext) {
        let mut checks = IdentityChecks::default();
        for node in ctx.nodes() {
            match node.kind() {
                AstKind::ObjectProperty(property) => {
                    let is_false = matches!(
                        property.value.without_parentheses(),
                        Expression::BooleanLiteral(value) if !value.value
                    );
                    if is_false
                        && key_name(&property.key).is_some_and(|key| {
                            matches!(key.as_ref(), "rejectUnauthorized" | "strictSSL" | "verify")
                        })
                    {
                        report_disabled(property.span, ctx);
                    }
                    if check_property_key(&property.key, "checkServerIdentity") {
                        checks.add(node.id(), property.span, &property.value, ctx);
                    }
                }
                AstKind::ObjectMethodProperty(property) => {
                    if check_property_key(&property.key, "checkServerIdentity") {
                        checks.insert(node.id(), property.span, property.value.node_id.get());
                    }
                }
                AstKind::AssignmentExpression(assignment) => {
                    let Some(target) = Member::of_target(&assignment.left) else { continue };
                    let property = target.property_name();
                    if assignment.operator == AssignmentOperator::Assign
                        && property.as_deref() == Some("checkServerIdentity")
                    {
                        checks.add(node.id(), assignment.span, &assignment.right, ctx);
                        continue;
                    }
                    let is_env =
                        Member::of(without_type_wrapper(target.object)).is_some_and(|env| {
                            identifier_name(env.object) == Some("process")
                                && env.is_named_one_of(&["env"])
                        });
                    let sets = assignment.operator == AssignmentOperator::Assign
                        || assignment.operator.is_logical();
                    if !is_env
                        || property.as_deref() != Some("NODE_TLS_REJECT_UNAUTHORIZED")
                        || !sets
                    {
                        continue;
                    }
                    let right = assignment.right.without_parentheses();
                    if static_string(right).is_some_and(|value| value == "0")
                        || matches!(right, Expression::NumericLiteral(value) if value.value == 0.0)
                    {
                        report_disabled(assignment.span, ctx);
                    }
                }
                AstKind::ThrowStatement(_) => {
                    if let Some(check) = checks.around(node.id(), ctx) {
                        check.can_report_mismatch = true;
                    }
                }
                AstKind::ReturnStatement(statement) => {
                    let owner = ctx.nodes().ancestors(node.id()).find(|ancestor| {
                        matches!(
                            ancestor.kind(),
                            AstKind::Function(_) | AstKind::ArrowFunctionExpression(_)
                        )
                    });
                    let Some(owner) = owner.map(oxc_semantic::AstNode::id) else { continue };
                    if let Some(check) = checks.around(node.id(), ctx)
                        && check.implementation == owner
                        && statement.argument.as_ref().is_some_and(|value| !is_not_an_error(value))
                    {
                        check.can_report_mismatch = true;
                    }
                }
                _ => {}
            }
        }
        let mut stubs: Vec<Span> = checks
            .0
            .into_values()
            .filter(|check| !check.can_report_mismatch)
            .map(|check| check.span)
            .collect();
        stubs.sort_unstable_by_key(GetSpan::span);
        for span in stubs {
            report_stub(span, ctx);
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoDisabledCertificateValidation>();
}
