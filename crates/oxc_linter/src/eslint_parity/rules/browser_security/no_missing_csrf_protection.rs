use cow_utils::CowUtils;
use std::cell::OnceCell;

use lazy_regex::{Regex, RegexBuilder};
use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{Argument, ArrayExpressionElement, CallExpression, Expression, Statement},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::ScopeId;
use oxc_span::{GetSpan, Span};
use oxc_str::CompactStr;

use crate::{
    context::{ContextHost, LintContext},
    eslint_parity::utils::{
        browser_security_b::{
            Member, is_module_binding_from, is_test_file, resolve_initializer,
        },
        browser_security_b_server::{chained_route_registration, route_registration},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoMissingCsrfProtection(Box<Options>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Allows missing CSRF protection in test files.
    allow_in_tests: bool,
    /// Names of CSRF middleware. An empty list means the default names.
    csrf_middleware_patterns: Vec<CompactStr>,
    /// HTTP methods that require CSRF protection. An empty list means `post`, `put`, `delete`
    /// and `patch`.
    protected_methods: Vec<CompactStr>,
    /// Patterns for code that is safe to ignore.
    ignore_patterns: Vec<CompactStr>,
}

/// A pattern, or the text to look for when it is not a valid pattern.
#[derive(Debug, Clone)]
enum Pattern {
    Regex(Regex),
    Text(String),
}

#[derive(Debug, Clone)]
struct Options {
    allow_in_tests: bool,
    names: Vec<CompactStr>,
    /// In lowercase.
    methods: Vec<String>,
    ignore: Vec<Pattern>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires CSRF middleware on an Express route that changes state.
    ///
    /// ### Why is this bad?
    ///
    /// Without it another site can submit the request with the visitor's cookies.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const app = require("express")();
    /// app.post("/pay", pay);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const app = require("express")();
    /// app.post("/pay", csrfProtection, pay);
    /// ```
    NoMissingCsrfProtection,
    browser_security,
    correctness,
    suggestion,
    config = Config,
    version = "1.100.0",
    short_description = "Require CSRF protection on state-changing routes.",
);

/// `suppliesCsrfProtection`: the middleware comes from a CSRF package or has a CSRF name.
fn supplies_csrf<'a>(
    expression: &'a Expression<'a>,
    scope_id: ScopeId,
    names: &[CompactStr],
    seen: &mut FxHashSet<Span>,
    ctx: &LintContext<'a>,
) -> bool {
    let expression = expression.without_parentheses();
    if !seen.insert(expression.span()) {
        return false;
    }
    let callee = match expression {
        Expression::CallExpression(call) => call.callee.without_parentheses(),
        expression => expression,
    };
    let semantic = ctx.semantic();
    let from = |module, path| is_module_binding_from(callee, scope_id, semantic, module, path);
    if ["csurf", "csrf", "tiny-csrf", "edge-csrf", "csrf-csrf", "@dr.pogodin/csurf"]
        .into_iter()
        .any(|module| from(module, &[]))
        || from("lusca", &["csrf"])
    {
        return true;
    }
    let Expression::Identifier(identifier) = callee else { return false };
    if names.iter().any(|name| name.as_str() == identifier.name.as_str()) {
        return true;
    }
    resolve_initializer(identifier, semantic)
        .is_some_and(|init| supplies_csrf(init, scope_id, names, seen, ctx))
}

/// Whether a top-level `something.use(…)` mounts CSRF middleware for every route.
fn has_global_csrf<'a>(names: &[CompactStr], ctx: &LintContext<'a>) -> bool {
    ctx.nodes().program().body.iter().any(|statement| {
        let Statement::ExpressionStatement(statement) = statement else { return false };
        let Expression::CallExpression(call) = statement.expression.without_parentheses() else {
            return false;
        };
        let is_use = Member::of(&call.callee)
            .is_some_and(|callee| callee.is_named_one_of(&["use"]));
        let scope_id = ctx.nodes().get_node(call.node_id.get()).scope_id();
        is_use
            && call.arguments.iter().filter_map(Argument::as_expression).any(|argument| {
                supplies_csrf(argument, scope_id, names, &mut FxHashSet::default(), ctx)
            })
    })
}

impl NoMissingCsrfProtection {
    fn is_ignored(&self, text: &str) -> bool {
        self.0.ignore.iter().any(|pattern| match pattern {
            Pattern::Regex(regex) => regex.is_match(text),
            Pattern::Text(needle) => text.cow_to_lowercase().contains(needle),
        })
    }

    fn check<'a>(
        &self,
        call: &'a CallExpression<'a>,
        scope_id: ScopeId,
        global: &OnceCell<bool>,
        ctx: &LintContext<'a>,
    ) {
        if self.is_ignored(ctx.source_range(call.span)) {
            return;
        }
        let semantic = ctx.semantic();
        let methods = &self.0.methods;
        let Some(registration) = route_registration(call, scope_id, semantic, methods)
            .or_else(|| chained_route_registration(call, scope_id, semantic, methods))
        else {
            return;
        };
        let protects = |middleware: &'a Expression<'a>| {
            supplies_csrf(middleware, scope_id, &self.0.names, &mut FxHashSet::default(), ctx)
        };
        // The first argument is the path, unless `.route(path)` took it
        let handlers = call.arguments.iter().skip(usize::from(registration.path.is_some()));
        let is_protected = handlers.filter_map(Argument::as_expression).any(|argument| {
            match argument.without_parentheses() {
                Expression::ArrayExpression(array) => array
                    .elements
                    .iter()
                    .filter_map(ArrayExpressionElement::as_expression)
                    .any(protects),
                argument => protects(argument),
            }
        });
        if is_protected || *global.get_or_init(|| has_global_csrf(&self.0.names, ctx)) {
            return;
        }
        let method = registration.method;
        let upper = method.cow_to_uppercase();
        let diagnostic = OxcDiagnostic::warn(format!(
            "🔒 CWE-352 OWASP:A01-Broken CVSS:8.8 | Missing CSRF protection detected: {upper} route handler missing CSRF protection | HIGH\n   Fix: Add CSRF middleware: app.{method}(\"/path\", csrf(), handler) or use app.use(csrf()) globally | https://cwe.mitre.org/data/definitions/352.html"
        ))
        .with_label(call.span);
        let first = call.arguments.first().map(|argument| {
            argument.as_expression().map_or_else(
                || argument.span(),
                |expression| expression.without_parentheses().span(),
            )
        });
        let Some(first) = first else {
            ctx.diagnostic(diagnostic);
            return;
        };
        ctx.diagnostic_with_suggestion(diagnostic, |fixer| {
            let fix = match registration.path {
                Some(path) => fixer
                    .insert_text_after_range(path.without_parentheses().span(), ", csrf()"),
                None => fixer.insert_text_before_range(first, "csrf(), "),
            };
            fix.with_message("ℹ️ Add CSRF middleware | LOW\n   Fix: app.use(csrf({ cookie: true })) | https://github.com/expressjs/csurf")
        });
    }
}

impl Options {
    /// Fills in the default names and methods, and compiles the ignore patterns.
    fn new(config: Config) -> Self {
        let or_default = |given: Vec<CompactStr>, default: &[&str]| {
            if given.is_empty() {
                default.iter().copied().map(CompactStr::from).collect()
            } else {
                given
            }
        };
        let names = or_default(
            config.csrf_middleware_patterns,
            &[
                "csrf",
                "csurf",
                "csrfProtection",
                "verifyCsrfToken",
                "csrfToken",
                "validateCsrf",
                "checkCsrf",
                "csrfMiddleware",
            ],
        );
        let methods = or_default(config.protected_methods, &["post", "put", "delete", "patch"])
            .iter()
            .map(|method| method.cow_to_lowercase().into_owned())
            .collect();
        let ignore = config
            .ignore_patterns
            .iter()
            .map(|pattern| {
                RegexBuilder::new(pattern)
                    .case_insensitive(true)
                    .build()
                    .map_or_else(|_| Pattern::Text(pattern.cow_to_lowercase().into_owned()), Pattern::Regex)
            })
            .collect();
        Self { allow_in_tests: config.allow_in_tests, names, methods, ignore }
    }
}

impl Default for Options {
    fn default() -> Self {
        Self::new(Config::default())
    }
}

impl Rule for NoMissingCsrfProtection {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(Options::new(config.into_inner()))))
    }

    fn should_run(&self, ctx: &ContextHost) -> bool {
        !(self.0.allow_in_tests && is_test_file(ctx.file_path()))
    }

    // One pass, so the search for global middleware runs at most once per file
    fn run_once(&self, ctx: &LintContext) {
        let global = OnceCell::new();
        for node in ctx.nodes() {
            if let AstKind::CallExpression(call) = node.kind() {
                self.check(call, node.scope_id(), &global, ctx);
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoMissingCsrfProtection>();
}
