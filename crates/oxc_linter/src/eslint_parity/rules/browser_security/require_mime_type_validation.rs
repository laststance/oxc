use rustc_hash::FxHashSet;

use oxc_ast::{
    AstKind,
    ast::{Argument, CallExpression, Expression, ObjectExpression, ObjectPropertyKind},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        browser_security_b::{
            Member, identifier_name, key_name, module_binding, resolve_initializer,
        },
        js_text::{js_text, literal_value},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct RequireMimeTypeValidation;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a media type check where files are uploaded.
    ///
    /// ### Why is this bad?
    ///
    /// Without one a visitor can upload a script or an executable.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const multer = require("multer");
    /// app.post("/upload", multer({ dest: "uploads" }).single("file"));
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const multer = require("multer");
    /// app.post("/upload", multer({ fileFilter }).single("file"));
    /// ```
    RequireMimeTypeValidation,
    browser_security,
    correctness,
    version = "1.100.0",
    short_description = "Require MIME type validation for file uploads.",
);

const NO_FILE_FILTER: &str = "🔒 CWE-434 OWASP:A04-Cryptographic CVSS:8.8 | File upload without MIME type validation - unrestricted upload vulnerability | HIGH\n   Fix: Add a fileFilter option that compares file.mimetype against an exact allowlist. A limits option caps file SIZE and validates no type. | https://cwe.mitre.org/data/definitions/434.html";
const NO_TYPE_CHECK: &str = "🔒 CWE-434 OWASP:A04-Cryptographic CVSS:8.8 | Selected files are uploaded without any media-type check in this handler - unrestricted upload vulnerability. | HIGH\n   Fix: Compare file.type for exact equality against an allowlist before uploading. The accept attribute is a UI hint and is not enforced. | https://cwe.mitre.org/data/definitions/434.html";

fn report(message: &'static str, span: Span, ctx: &LintContext<'_>) {
    ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
}

/// Whether the text is a media type such as `image/png` or the start of one.
fn is_media_type(text: &str) -> bool {
    text.split_once('/').is_some_and(|(kind, _)| {
        matches!(
            kind,
            "application"
                | "audio"
                | "example"
                | "font"
                | "haptics"
                | "image"
                | "message"
                | "model"
                | "multipart"
                | "text"
                | "video"
        )
    })
}

/// Whether a string literal or the start of a template names a media type.
fn is_media_type_literal<'a>(expression: &'a Expression<'a>) -> bool {
    match expression.without_parentheses() {
        Expression::StringLiteral(literal) => is_media_type(&js_text(literal.value)),
        Expression::TemplateLiteral(template) => template
            .quasis
            .first()
            .and_then(|quasi| quasi.value.cooked)
            .is_some_and(|cooked| is_media_type(&js_text(cooked))),
        _ => false,
    }
}

fn is_read_of<'a>(expression: &'a Expression<'a>, property: &str) -> bool {
    Member::of(expression)
        .is_some_and(|member| member.property_name().is_some_and(|name| name == property))
}

/// The `multer(…)` call that the expression is or holds.
fn multer_call<'a>(
    expression: &'a Expression<'a>,
    seen: &mut FxHashSet<Span>,
    ctx: &LintContext<'a>,
) -> Option<&'a CallExpression<'a>> {
    let expression = expression.without_parentheses();
    // The original overflows its stack on a cycle of variables
    if !seen.insert(expression.span()) {
        return None;
    }
    match expression {
        Expression::CallExpression(call) => module_binding(&call.callee, ctx.semantic())
            .is_some_and(|binding| binding.module == "multer")
            .then_some(call),
        Expression::Identifier(identifier) => {
            multer_call(resolve_initializer(identifier, ctx.semantic())?, seen, ctx)
        }
        _ => None,
    }
}

fn has_property(object: &ObjectExpression<'_>, name: &str) -> bool {
    object.properties.iter().any(|property| {
        let key = match property {
            ObjectPropertyKind::ObjectProperty(property) => &property.key,
            ObjectPropertyKind::MethodProperty(property) => &property.key,
            ObjectPropertyKind::SpreadProperty(_) => return false,
        };
        key_name(key).is_some_and(|key| key == name)
    })
}

/// Whether the call sends a body somewhere.
fn is_upload(call: &CallExpression<'_>) -> bool {
    if identifier_name(&call.callee) == Some("fetch")
        && let Some(Expression::ObjectExpression(options)) = call
            .arguments
            .get(1)
            .and_then(Argument::as_expression)
            .map(Expression::without_parentheses)
    {
        return has_property(options, "body");
    }
    let Some(callee) = Member::of(&call.callee) else { return false };
    match callee.property_name().as_deref() {
        Some("send") => !call.arguments.is_empty(),
        Some("append") => call.arguments.len() >= 2,
        _ => false,
    }
}

/// The function, or other body with variables of its own, that the node is written in.
fn enclosing_function(node_id: NodeId, ctx: &LintContext<'_>) -> Span {
    let mut child = ctx.nodes().kind(node_id).span();
    for ancestor in ctx.nodes().ancestor_kinds(node_id) {
        match ancestor {
            AstKind::Function(_)
            | AstKind::ArrowFunctionExpression(_)
            | AstKind::StaticBlock(_)
            | AstKind::TSExternalModuleDeclaration(_)
            | AstKind::TSNamespaceDeclaration(_)
            | AstKind::TSGlobalDeclaration(_) => return ancestor.span(),
            // A class field initializer is a scope of its own
            AstKind::PropertyDefinition(property)
                if property.value.as_ref().is_some_and(|value| value.span() == child) =>
            {
                return child;
            }
            AstKind::AccessorProperty(property)
                if property.value.as_ref().is_some_and(|value| value.span() == child) =>
            {
                return child;
            }
            AstKind::Program(program) => return program.span,
            _ => {}
        }
        child = ancestor.span();
    }
    child
}

/// Where the file reads `.files`, and where it looks at a media type.
#[derive(Default)]
struct Evidence {
    files: Vec<Span>,
    types: Vec<Span>,
}

impl Evidence {
    fn collect(ctx: &LintContext<'_>) -> Self {
        let mut evidence = Self::default();
        for node in ctx.nodes() {
            match node.kind() {
                AstKind::StaticMemberExpression(member) => {
                    evidence.member(member.property.name.as_str(), member.span);
                }
                AstKind::ComputedMemberExpression(member) => {
                    if let Some(name) =
                        crate::eslint_parity::utils::browser_security_b::static_string(
                            &member.expression,
                        )
                    {
                        evidence.member(&name, member.span);
                    }
                }
                AstKind::StringLiteral(literal) => {
                    if is_media_type(&literal_value(literal, ctx)) {
                        evidence.types.push(literal.span);
                    }
                }
                AstKind::TemplateLiteral(template) => {
                    let cooked = template.quasis.first().and_then(|quasi| quasi.value.cooked);
                    if cooked.is_some_and(|cooked| is_media_type(&js_text(cooked))) {
                        evidence.types.push(template.span);
                    }
                }
                _ => {}
            }
        }
        evidence
    }

    fn member(&mut self, name: &str, span: Span) {
        match name {
            "files" => self.files.push(span),
            "type" => self.types.push(span),
            _ => {}
        }
    }
}

impl Rule for RequireMimeTypeValidation {
    // One pass in source order, because only the first upload of a function is reported
    fn run_once(&self, ctx: &LintContext) {
        let mut evidence = None;
        let mut reported = FxHashSet::default();
        for node in ctx.nodes() {
            let AstKind::CallExpression(call) = node.kind() else { continue };
            let callee = Member::of(&call.callee);
            let method = callee.as_ref().and_then(Member::property_name);
            if let (Some(callee), Some(method)) = (callee.as_ref(), method.as_deref()) {
                // `file.type.startsWith("image/")` also lets `image/svg+xml` through
                if matches!(
                    method,
                    "startsWith"
                        | "endsWith"
                        | "includes"
                        | "indexOf"
                        | "lastIndexOf"
                        | "search"
                        | "match"
                ) && is_read_of(callee.object, "type")
                    && call
                        .arguments
                        .iter()
                        .filter_map(Argument::as_expression)
                        .any(is_media_type_literal)
                {
                    ctx.diagnostic(
                        OxcDiagnostic::warn(format!(
                            "🔒 CWE-434 OWASP:A04-Cryptographic CVSS:8.8 | A media type tested with {method} rather than compared for equality. \"image/svg+xml\" satisfies a prefix test for \"image/\" and then executes script when the file is served back. | HIGH\n   Fix: Compare the type for exact equality against an allowlist: ALLOWED.has(file.type). | https://cwe.mitre.org/data/definitions/434.html"
                        ))
                        .with_label(call.span),
                    );
                    continue;
                }
                if matches!(method, "single" | "array" | "fields" | "any" | "none")
                    && let Some(factory) =
                        multer_call(callee.object, &mut FxHashSet::default(), ctx)
                {
                    let config =
                        factory.arguments.first().and_then(Argument::as_expression).and_then(
                            |argument| match argument.without_parentheses() {
                                Expression::Identifier(identifier) => {
                                    resolve_initializer(identifier, ctx.semantic())
                                }
                                argument => Some(argument),
                            },
                        );
                    if !matches!(config, Some(Expression::ObjectExpression(object))
                        if has_property(object, "fileFilter"))
                    {
                        report(NO_FILE_FILTER, call.span, ctx);
                    }
                    continue;
                }
            }
            if !is_upload(call) {
                continue;
            }
            let scope = enclosing_function(node.id(), ctx);
            if reported.contains(&scope) {
                continue;
            }
            let evidence = evidence.get_or_insert_with(|| Evidence::collect(ctx));
            let within = |spans: &[Span]| spans.iter().any(|span| scope.contains_inclusive(*span));
            if within(&evidence.files) && !within(&evidence.types) {
                reported.insert(scope);
                report(NO_TYPE_CHECK, call.span, ctx);
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<RequireMimeTypeValidation>();
}
