use oxc_ast::{
    AstKind,
    ast::{
        ArrowFunctionBody, Directive, Expression, FunctionBody, MethodDefinitionKind,
        ModuleExportName, ObjectMethodKind, Statement,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::{ContextHost, LintContext},
    eslint_parity::utils::eslint_react::{
        Definition, first_definition, is_function, parent, unwrap, unwrap_expression,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct RscFunctionDefinition;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Checks `use server` and `use client` directives and requires Server Functions to be
    /// `async`.
    ///
    /// ### Why is this bad?
    ///
    /// A Server Function that is not `async`, or a directive in the wrong place, does not work
    /// the way it reads.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// "use server";
    /// export function save() {}
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// "use server";
    /// export async function save() {}
    /// ```
    RscFunctionDefinition,
    eslint_react,
    correctness,
    tokens,
    fix = fix,
    version = "1.100.0",
    short_description = "Check Client and Server Function definitions.",
);

const FILE: &str = "Functions exported from files with `use server` directive are React Server Functions and therefore must be async.";
const LOCAL: &str =
    "Functions with `use server` directive are React Server Functions and therefore must be async.";

/// How a statement spells a directive.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Spelling {
    /// A string that is not at the start of its file or function.
    Misplaced,
    /// A template literal.
    Backtick,
}

/// The directive that a statement that is not one tries to be.
fn match_directive(statement: &Statement) -> Option<(Spelling, &'static str, Span)> {
    let Statement::ExpressionStatement(statement) = statement else { return None };
    let (spelling, value) = match statement.expression.without_parentheses() {
        Expression::StringLiteral(literal) => (Spelling::Misplaced, literal.value.as_str()?),
        Expression::TemplateLiteral(template) if template.expressions.is_empty() => {
            (Spelling::Backtick, template.quasis.first()?.value.cooked?.as_str()?)
        }
        _ => return None,
    };
    Some((spelling, directive_name(value)?, statement.span))
}

/// The two directives that the rule checks. `match_directive` and `check_function` call it.
fn directive_name(value: &str) -> Option<&'static str> {
    ["use client", "use server"].into_iter().find(|name| *name == value)
}

/// Whether a file or a function starts with `use server`. `run` and `check_function` ask.
fn has_server_directive(directives: &[Directive]) -> bool {
    directives.iter().any(|directive| directive.directive == "use server")
}

/// The text of a message with the directive name in it.
fn directive_message(spelling: Option<Spelling>, name: &str, in_function: bool) -> String {
    if spelling == Some(Spelling::Backtick) {
        return format!(
            "The '{name}' directive must be written with single or double quotes, not backticks."
        );
    }
    if !in_function {
        return format!(
            "The '{name}' directive must be at the very beginning of the file, before any imports or other code."
        );
    }
    // Only a file can be a client module
    if name == "use client" {
        return format!(
            "The '{name}' directive can only be used at the top of a file, not inside a function body."
        );
    }
    format!("The '{name}' directive must be at the very beginning of the function body.")
}

/// Where `async` goes in front of a function, if anywhere.
fn async_position<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> Option<u32> {
    let AstKind::Function(function) = node else { return Some(node.span().start) };
    match parent(node, ctx) {
        AstKind::ObjectMethodProperty(property) => {
            // Getters and setters cannot be `async`
            (property.kind == ObjectMethodKind::Method).then_some(property.span.start)
        }
        AstKind::MethodDefinition(method) => {
            if method.kind != MethodDefinitionKind::Method {
                return None;
            }
            let source_code = ctx.source_code();
            let mut target = method.key.span().start;
            if method.key.is_computed() {
                let key = method.key.as_expression()?.without_parentheses().span();
                let bracket = source_code.token_before(key.start)?;
                if source_code.value(bracket) != "[" {
                    return None;
                }
                target = bracket.start();
            }
            if function.generator {
                let star = source_code.token_before(target)?;
                if source_code.value(star) != "*" {
                    return None;
                }
                target = star.start();
            }
            Some(target)
        }
        _ => Some(function.span.start),
    }
}

/// Reports `node` if it is a function without `async`.
fn require_async<'a>(ctx: &LintContext<'a>, node: AstKind<'a>, message: &'static str) {
    let node = unwrap(node);
    if !is_function(node) {
        return;
    }
    let is_async = match node {
        AstKind::ArrowFunctionExpression(arrow) => arrow.r#async,
        AstKind::Function(function) => function.r#async,
        _ => return,
    };
    if is_async {
        return;
    }
    let diagnostic = OxcDiagnostic::warn(message).with_label(node.span());
    match async_position(node, ctx) {
        Some(at) => ctx.diagnostic_with_fix(diagnostic, |fixer| {
            fixer.insert_text_before_range(Span::empty(at), "async ").with_message("Add `async`.")
        }),
        None => ctx.diagnostic(diagnostic),
    }
}

/// Whether `check_function` can report anything for a body. `run` asks before it searches the file.
fn has_directive_like(body: &FunctionBody) -> bool {
    let is_wanted = |directive: &Directive| {
        directive.directive == "use server"
            || directive.expression.value.as_str().and_then(directive_name).is_some()
    };
    body.directives.iter().any(is_wanted)
        || body.statements.iter().any(|statement| match_directive(statement).is_some())
}

/// Checks the directives of one function, and that a Server Function is `async`.
fn check_function<'a>(ctx: &LintContext<'a>, node: AstKind<'a>, body: &FunctionBody<'a>) {
    let report = |message: String, span: Span| {
        ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
    };
    // A real directive is only wrong when it is `use client`
    for directive in &body.directives {
        if directive.expression.value.as_str().and_then(directive_name) == Some("use client") {
            report(directive_message(None, "use client", true), directive.span);
        }
    }
    for statement in &body.statements {
        if let Some((spelling, name, span)) = match_directive(statement) {
            report(directive_message(Some(spelling), name, true), span);
        }
    }
    if has_server_directive(&body.directives) {
        require_async(ctx, node, LOCAL);
    }
}

/// The function that an exported name stands for.
fn require_async_name<'a>(name: AstKind<'a>, ctx: &LintContext<'a>) {
    if let Some(value) = first_definition(name, ctx).and_then(Definition::value) {
        require_async(ctx, value, FILE);
    }
}

impl Rule for RscFunctionDefinition {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let is_server_file = || has_server_directive(&ctx.nodes().program().directives);
        match node.kind() {
            AstKind::Program(program) => {
                for statement in &program.body {
                    if let Some((spelling, name, span)) = match_directive(statement) {
                        ctx.diagnostic(
                            OxcDiagnostic::warn(directive_message(Some(spelling), name, false))
                                .with_label(span),
                        );
                    }
                }
            }
            AstKind::Function(function) => {
                if is_function(node.kind())
                    && let Some(body) = &function.body
                    && has_directive_like(body)
                    && (text.contains("use server") || text.contains("use client"))
                {
                    check_function(ctx, node.kind(), body);
                }
            }
            AstKind::ArrowFunctionExpression(arrow) => {
                if let ArrowFunctionBody::FunctionBody(body) = &arrow.body
                    && has_directive_like(body)
                    && (text.contains("use server") || text.contains("use client"))
                {
                    check_function(ctx, node.kind(), body);
                }
            }
            AstKind::ExportDefaultDeclaration(export) if is_server_file() => {
                let declaration = &export.declaration;
                if let Some(expression) = declaration.as_expression() {
                    match unwrap_expression(expression) {
                        name @ AstKind::IdentifierReference(_) => require_async_name(name, ctx),
                        value => require_async(ctx, value, FILE),
                    }
                } else if let oxc_ast::ast::ExportDefaultDeclarationKind::FunctionDeclaration(
                    function,
                ) = declaration
                {
                    require_async(ctx, AstKind::Function(function), FILE);
                }
            }
            AstKind::ExportDeclaration(export) if is_server_file() => match &export.declaration {
                oxc_ast::ast::Declaration::VariableDeclaration(declaration) => {
                    for declarator in &declaration.declarations {
                        if let Some(init) = &declarator.init {
                            require_async(ctx, AstKind::from_expression(init), FILE);
                        }
                    }
                }
                oxc_ast::ast::Declaration::FunctionDeclaration(function) => {
                    require_async(ctx, AstKind::Function(function), FILE);
                }
                _ => {}
            },
            AstKind::ExportNamedDeclaration(export) if is_server_file() => {
                for specifier in &export.specifiers {
                    if let ModuleExportName::IdentifierReference(name) = &specifier.local {
                        require_async_name(AstKind::IdentifierReference(name), ctx);
                    }
                }
            }
            _ => {}
        }
    }

    fn should_run(&self, ctx: &ContextHost) -> bool {
        ctx.source_text().contains("use server") || ctx.source_text().contains("use client")
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<RscFunctionDefinition>();
}
