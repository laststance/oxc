use cow_utils::CowUtils;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{Argument, CallExpression, Expression, ObjectExpression, ObjectPropertyKind},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_str::CompactStr;

use crate::{
    AstNode,
    context::{ContextHost, LintContext},
    eslint_parity::utils::{
        browser_security_b::{
            Member, estree_ancestors, is_test_file, key_name, resolve_initializer, static_string,
        },
        browser_security_b_server::{holds_request_origin, is_cors_call},
        ecma_regex::EcmaRegex,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoMissingCorsCheck(Box<(Config, Vec<EcmaRegex>)>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Allows missing CORS checks in test files.
    allow_in_tests: bool,
    /// CORS libraries whose wildcard origins are not reported.
    trusted_libraries: Vec<CompactStr>,
    /// Patterns for code that is safe to ignore.
    ignore_patterns: Vec<CompactStr>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires CORS to check the origin of a request.
    ///
    /// ### Why is this bad?
    ///
    /// Allowing every origin lets any site read the answers your server gives to its visitors.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import cors from "cors";
    /// app.use(cors());
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import cors from "cors";
    /// app.use(cors({ origin: "https://example.com" }));
    /// ```
    NoMissingCorsCheck,
    browser_security,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Require CORS origin checks.",
);

const VALIDATE_ORIGIN: &str = "Use origin validation: app.use(cors({ origin: (origin, callback) => { if (allowedOrigins.includes(origin)) callback(null, true); else callback(new Error(\"Not allowed\")); } } }));";
const VALIDATE_HEADER: &str = "Validate origin before setting header: res.setHeader(\"Access-Control-Allow-Origin\", allowedOrigins.includes(origin) ? origin : \"null\");";
const ALLOW_ORIGIN: &str = "access-control-allow-origin";

fn report(issue: &str, safe_alternative: &str, span: Span, ctx: &LintContext<'_>) {
    ctx.diagnostic(
        OxcDiagnostic::warn(format!(
            "🔒 CWE-346 OWASP:A01-Broken CVSS:7.5 | Missing CORS validation detected: {issue} | HIGH\n   Fix: {safe_alternative} | https://cwe.mitre.org/data/definitions/346.html"
        ))
        .with_label(span),
    );
}

/// The key of a property in lowercase, if the code spells it out.
fn lowercase_key(property: &ObjectPropertyKind<'_>) -> Option<String> {
    let key = match property {
        ObjectPropertyKind::ObjectProperty(property) => &property.key,
        ObjectPropertyKind::MethodProperty(property) => &property.key,
        ObjectPropertyKind::SpreadProperty(_) => return None,
    };
    key_name(key).map(|key| key.cow_to_lowercase().into_owned())
}

fn is_origin_key(key: &str) -> bool {
    matches!(key, "origin" | "allowedorigins")
}

/// Whether something between the call and its function makes it conditional.
fn is_guarded(node_id: NodeId, ctx: &LintContext<'_>) -> bool {
    estree_ancestors(node_id, ctx.semantic())
        .find_map(|parent| match parent {
            AstKind::IfStatement(_)
            | AstKind::ConditionalExpression(_)
            | AstKind::LogicalExpression(_) => Some(true),
            AstKind::Function(_) | AstKind::ArrowFunctionExpression(_) => Some(false),
            _ => None,
        })
        .unwrap_or(false)
}

impl NoMissingCorsCheck {
    /// Whether an ignore pattern matches the code of the call.
    fn is_ignored(&self, span: Span, ctx: &LintContext<'_>) -> bool {
        let text = ctx.source_range(span);
        self.0.1.iter().any(|pattern| pattern.is_match(text))
    }

    fn is_trusted<'a>(&self, call: &CallExpression<'a>, ctx: &LintContext<'a>) -> bool {
        let callee = ctx.source_range(call.callee.without_parentheses().span()).cow_to_lowercase();
        self.0
            .0
            .trusted_libraries
            .iter()
            .any(|library| callee.contains(&*library.cow_to_lowercase()))
    }

    /// `cors()` or `cors({ … })` without an `origin` key.
    fn check_missing_origin<'a>(&self, call: &'a CallExpression<'a>, ctx: &LintContext<'a>) {
        if !is_cors_call(call, ctx.semantic()) {
            return;
        }
        let is_missing = match call.arguments.first() {
            None => true,
            Some(argument) => matches!(
                argument.as_expression().map(Expression::without_parentheses),
                Some(Expression::ObjectExpression(object))
                    if object.properties.iter().all(|property| {
                        lowercase_key(property).is_some_and(|key| !is_origin_key(&key))
                    })
            ),
        };
        if is_missing && !self.is_ignored(call.span, ctx) {
            report(
                "CORS middleware without an origin option allows every origin (the cors default is *)",
                VALIDATE_ORIGIN,
                call.span,
                ctx,
            );
        }
    }

    /// `cors({ origin: "*" })` and `cors({ origin: true })`.
    fn check_wildcard_origin<'a>(&self, call: &'a CallExpression<'a>, ctx: &LintContext<'a>) {
        if !is_cors_call(call, ctx.semantic())
            || self.is_trusted(call, ctx)
            || self.is_ignored(call.span, ctx)
        {
            return;
        }
        let check = |value: &Expression<'a>, span: Span| {
            let issue = match value {
                Expression::StringLiteral(literal) if literal.value.as_str() == Some("*") => {
                    "Wildcard CORS origin (*) allows all origins"
                }
                Expression::BooleanLiteral(literal) if literal.value => {
                    "origin: true reflects the request Origin header, allowing every origin — and unlike \"*\" it still works with credentials"
                }
                _ => return,
            };
            report(issue, VALIDATE_ORIGIN, span, ctx);
        };
        for argument in call.arguments.iter().filter_map(Argument::as_expression) {
            let argument = argument.without_parentheses();
            if argument.is_literal() && !matches!(argument, Expression::TemplateLiteral(_)) {
                check(argument, argument.span());
                continue;
            }
            let (options, is_inline): (Option<&'a Expression<'a>>, bool) = match argument {
                Expression::Identifier(identifier) => {
                    (resolve_initializer(identifier, ctx.semantic()), false)
                }
                argument => (Some(argument), true),
            };
            let Some(Expression::ObjectExpression(object)) = options else { continue };
            let object: &ObjectExpression<'a> = object;
            for property in &object.properties {
                let ObjectPropertyKind::ObjectProperty(property) = property else { continue };
                // A key that is not written out may be `origin`
                if key_name(&property.key)
                    .is_some_and(|key| !is_origin_key(&key.cow_to_lowercase()))
                {
                    continue;
                }
                let value = property.value.without_parentheses();
                // Points at the call's argument when the value sits in a variable
                check(value, if is_inline { value.span() } else { argument.span() });
            }
        }
    }

    /// An `Access-Control-Allow-Origin` header that is `*` or echoes the request.
    fn check_header<'a>(
        &self,
        node: &AstNode<'a>,
        call: &'a CallExpression<'a>,
        ctx: &LintContext<'a>,
    ) {
        let sets_header = Member::of(&call.callee)
            .is_some_and(|callee| callee.is_named_one_of(&["setHeader", "header"]));
        if !sets_header {
            return;
        }
        let Some(value) = call.arguments.get(1).and_then(Argument::as_expression) else { return };
        let is_allow_origin = call
            .arguments
            .first()
            .and_then(Argument::as_expression)
            .and_then(static_string)
            .is_some_and(|name| name.cow_to_lowercase() == ALLOW_ORIGIN);
        if !is_allow_origin || self.is_ignored(call.span, ctx) {
            return;
        }
        let span = value.without_parentheses().span();
        if holds_request_origin(value, ctx.semantic()) && !is_guarded(node.id(), ctx) {
            report(
                "Reflecting the request Origin header unchecked allows every origin",
                VALIDATE_HEADER,
                span,
                ctx,
            );
        }
        if static_string(value).is_some_and(|value| value == "*") {
            report("Wildcard CORS header allows all origins", VALIDATE_HEADER, span, ctx);
        }
    }
}

impl Rule for NoMissingCorsCheck {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let config = serde_json::from_value::<DefaultRuleConfig<Config>>(value)?.into_inner();
        // A pattern that does not compile ignores nothing, as in the original
        let patterns = config
            .ignore_patterns
            .iter()
            .filter_map(|pattern| EcmaRegex::new(pattern, "i").ok())
            .collect();
        Ok(Self(Box::new((config, patterns))))
    }

    fn should_run(&self, ctx: &ContextHost) -> bool {
        !(self.0.0.allow_in_tests && is_test_file(ctx.file_path()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::CallExpression(call) = node.kind() else { return };
        self.check_missing_origin(call, ctx);
        self.check_wildcard_origin(call, ctx);
        self.check_header(node, call, ctx);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoMissingCorsCheck>();
}
