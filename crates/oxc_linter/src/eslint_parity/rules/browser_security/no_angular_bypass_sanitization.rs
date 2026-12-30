use rustc_hash::FxHashSet;

use oxc_ast::{AstKind, ast::*};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        browser_security::{Member, identifier, is_test_file, key_name, static_string},
        browser_security_scope::{module_binding_from, module_binding_of_name},
        scope_manager::ScopeIndex,
        variables::scope_of,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoAngularBypassSanitization;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `DomSanitizer.bypassSecurityTrust*` on a value that is not a constant.
    ///
    /// ### Why is this bad?
    ///
    /// Angular stops sanitizing the value, so attacker data in it reaches the page as is.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// import { DomSanitizer } from "@angular/platform-browser";
    /// const sanitizer = inject(DomSanitizer);
    /// sanitizer.bypassSecurityTrustHtml(userInput);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// import { DomSanitizer } from "@angular/platform-browser";
    /// const sanitizer = inject(DomSanitizer);
    /// sanitizer.bypassSecurityTrustHtml("<b>Saved</b>");
    /// ```
    NoAngularBypassSanitization,
    browser_security,
    restriction,
    version = "1.100.0",
    short_description = "Disallow turning off Angular's sanitizer for dynamic values.",
);

impl Rule for NoAngularBypassSanitization {
    fn run_once(&self, ctx: &LintContext<'_>) {
        if is_test_file(ctx.file_path(), ctx.cwd()) {
            return;
        }
        // Names that are known to hold a `DomSanitizer`, and calls that may be on one
        let mut sanitizers = FxHashSet::default();
        let mut calls: Vec<(Span, &str, String)> = Vec::new();
        for node in ctx.nodes().iter() {
            let scope = || scope_of(node.id(), ctx);
            match node.kind() {
                AstKind::Function(function) if function.body.is_some() => {
                    note_parameters(ctx, &function.params, scope(), &mut sanitizers);
                }
                AstKind::ArrowFunctionExpression(arrow) => {
                    note_parameters(ctx, &arrow.params, scope(), &mut sanitizers);
                }
                AstKind::PropertyDefinition(property)
                    if property.r#type == PropertyDefinitionType::PropertyDefinition =>
                {
                    let Some(name) = key_name(&property.key) else { continue };
                    if is_annotated(ctx, property.type_annotation.as_deref(), scope())
                        || is_injected(ctx, property.value.as_ref(), scope())
                    {
                        sanitizers.insert(name.into_owned());
                    }
                }
                AstKind::VariableDeclarator(declarator) => {
                    let BindingPattern::BindingIdentifier(name) = &declarator.id else { continue };
                    if is_annotated(ctx, declarator.type_annotation.as_deref(), scope())
                        || is_injected(ctx, declarator.init.as_ref(), scope())
                    {
                        sanitizers.insert(name.name.to_string());
                    }
                }
                AstKind::CallExpression(call) => {
                    if let Some((receiver, method)) = bypass_call(call) {
                        calls.push((call.span, method, receiver));
                    }
                }
                _ => {}
            }
        }
        for (span, method, receiver) in calls {
            if sanitizers.contains(&receiver) {
                ctx.diagnostic(
                    OxcDiagnostic::warn(format!(
                        "🔒 CWE-79 OWASP:A05-Injection CVSS:6.1 | {method} marks this value as safe, so Angular stops sanitizing it and any markup or URL an attacker supplies reaches the page. | MEDIUM [SOC2,PCI-DSS,GDPR,ISO27001]\n   Fix: Bind the value and let Angular sanitize it. If it must be trusted, sanitize it first (DOMPurify) or build it from an allow-list of constants. | https://angular.dev/best-practices/security#trusting-safe-values"
                    ))
                    .with_label(span),
                );
            }
        }
    }
}

/// The receiver and method of a `bypassSecurityTrust*` call with a dynamic value.
fn bypass_call<'a>(call: &'a CallExpression<'a>) -> Option<(String, &'static str)> {
    let callee = Member::of(&call.callee)?;
    let name = callee.property_name()?;
    let method = [
        "bypassSecurityTrustHtml",
        "bypassSecurityTrustStyle",
        "bypassSecurityTrustScript",
        "bypassSecurityTrustUrl",
        "bypassSecurityTrustResourceUrl",
    ]
    .into_iter()
    .find(|method| *method == name)?;
    if call.arguments.first().and_then(Argument::as_expression).and_then(static_string).is_some() {
        return None;
    }
    let receiver = match identifier(callee.object) {
        Some(name) => name.name.to_string(),
        None => {
            let field = Member::of(callee.object)?;
            if !matches!(field.object, Expression::ThisExpression(_)) {
                return None;
            }
            field.property_name()?.into_owned()
        }
    };
    Some((receiver, method))
}

fn note_parameters<'a>(
    ctx: &LintContext<'a>,
    parameters: &FormalParameters<'a>,
    scope: ScopeIndex,
    sanitizers: &mut FxHashSet<String>,
) {
    for parameter in &parameters.items {
        if let BindingPattern::BindingIdentifier(name) = &parameter.pattern
            && is_annotated(ctx, parameter.type_annotation.as_deref(), scope)
        {
            sanitizers.insert(name.name.to_string());
        }
    }
}

fn is_dom_sanitizer(module: &str, path: &[std::borrow::Cow<'_, str>]) -> bool {
    module == "@angular/platform-browser" && matches!(path, [name] if name == "DomSanitizer")
}

/// Whether the type annotation is the imported `DomSanitizer`.
fn is_annotated<'a>(
    ctx: &LintContext<'a>,
    annotation: Option<&TSTypeAnnotation<'a>>,
    scope: ScopeIndex,
) -> bool {
    let Some(TSType::TSTypeReference(reference)) = annotation.map(|it| &it.type_annotation) else {
        return false;
    };
    let TSTypeName::IdentifierReference(name) = &reference.type_name else { return false };
    module_binding_of_name(name.name.as_str(), scope, ctx)
        .is_some_and(|binding| is_dom_sanitizer(&binding.module, &binding.path))
}

/// Whether the value is `inject(DomSanitizer)`.
fn is_injected<'a>(
    ctx: &LintContext<'a>,
    value: Option<&'a Expression<'a>>,
    scope: ScopeIndex,
) -> bool {
    let Some(Expression::CallExpression(call)) = value.map(Expression::without_parentheses) else {
        return false;
    };
    let callee = call.callee.without_parentheses();
    let is_inject = match identifier(callee) {
        Some(name) => name.name == "inject",
        None => Member::of(callee).is_some_and(|member| member.is_named_one_of(&["inject"])),
    };
    is_inject
        && call
            .arguments
            .first()
            .and_then(Argument::as_expression)
            .and_then(|argument| module_binding_from(argument, scope, ctx))
            .is_some_and(|binding| is_dom_sanitizer(&binding.module, &binding.path))
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoAngularBypassSanitization>();
}
