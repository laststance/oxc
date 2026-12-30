use rustc_hash::FxHashSet;

use oxc_ast::{
    AstKind,
    ast::{
        BindingPattern, CallExpression, Declaration, ExportDefaultDeclarationKind,
        ForStatementInit, ForStatementLeft, FormalParameters, ObjectPropertyKind, PropertyKey,
        Statement,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        eslint_react::{
            ancestors, argument, callee_name, enclosing_function, expression_kind,
            first_definition, is_function, is_same_assignment_target, unwrap, unwrap_expression,
        },
        eslint_react_web_api::{
            as_member, enclosing_effect_callback, is_effect_cleanup, is_effect_setup,
        },
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct WebApiNoLeakedFetch;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires that a `fetch` in an effect is aborted in its cleanup.
    ///
    /// ### Why is this bad?
    ///
    /// A request that outlives its effect can set state with a stale answer.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// useEffect(() => {
    ///   fetch(url).then(setData);
    /// }, [url]);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// useEffect(() => {
    ///   const controller = new AbortController();
    ///   fetch(url, { signal: controller.signal }).then(setData);
    ///   return () => controller.abort();
    /// }, [url]);
    /// ```
    WebApiNoLeakedFetch,
    eslint_react,
    suspicious,
    version = "1.100.0",
    short_description = "Require `fetch` in effects to be aborted.",
);

/// Whether a parameter is called `name`. `binds` calls it for functions.
fn params_bind(params: &FormalParameters, name: &str) -> bool {
    params
        .items
        .iter()
        .map(|param| &param.pattern)
        .chain(params.rest.as_ref().map(|rest| &rest.rest.argument))
        .any(|pattern| pattern_binds(pattern, name))
}

/// Whether a declaration pattern introduces `name`. The `binds` family calls it.
fn pattern_binds(pattern: &BindingPattern, name: &str) -> bool {
    pattern.get_binding_identifiers().iter().any(|id| id.name == name)
}

/// Whether a statement of a block declares `name`.
fn statement_binds(statement: &Statement, name: &str) -> bool {
    if let Some(declaration) = statement.as_declaration() {
        return declaration_binds(declaration, name);
    }
    match statement {
        Statement::ImportDeclaration(import) => {
            import.specifiers.iter().flatten().any(|specifier| specifier.local().name == name)
        }
        Statement::ExportDeclaration(export) => declaration_binds(&export.declaration, name),
        Statement::ExportDefaultDeclaration(export) => match &export.declaration {
            ExportDefaultDeclarationKind::FunctionDeclaration(function) => {
                function.body.is_some() && function.id.as_ref().is_some_and(|id| id.name == name)
            }
            ExportDefaultDeclarationKind::ClassDeclaration(class) => {
                class.id.as_ref().is_some_and(|id| id.name == name)
            }
            _ => false,
        },
        _ => false,
    }
}

/// Whether a declaration introduces `name`. `statement_binds` calls it.
fn declaration_binds(declaration: &Declaration, name: &str) -> bool {
    match declaration {
        // `declare function` has another type in ESTree, and does not count
        Declaration::FunctionDeclaration(function) => {
            function.body.is_some() && function.id.as_ref().is_some_and(|id| id.name == name)
        }
        Declaration::ClassDeclaration(class) => class.id.as_ref().is_some_and(|id| id.name == name),
        Declaration::VariableDeclaration(declaration) => {
            declaration.declarations.iter().any(|it| pattern_binds(&it.id, name))
        }
        Declaration::TSImportEqualsDeclaration(import) => import.id.name == name,
        Declaration::TSEnumDeclaration(declaration) => declaration.id.name == name,
        Declaration::TSNamespaceDeclaration(module) => module.id.name == name,
        _ => false,
    }
}

/// Whether this ancestor declares `name`, so that it does not mean the global.
fn binds(node: AstKind, name: &str) -> bool {
    let in_block = |statements: &[Statement]| {
        statements.iter().any(|statement| statement_binds(statement, name))
    };
    match node {
        AstKind::Function(function) => {
            is_function(node)
                && (function.is_expression()
                    && function.id.as_ref().is_some_and(|id| id.name == name)
                    || params_bind(&function.params, name))
        }
        AstKind::ArrowFunctionExpression(arrow) => params_bind(&arrow.params, name),
        AstKind::CatchClause(clause) => {
            clause.param.as_ref().is_some_and(|param| pattern_binds(&param.pattern, name))
        }
        AstKind::FunctionBody(body) => in_block(&body.statements),
        AstKind::BlockStatement(block) => in_block(&block.body),
        AstKind::StaticBlock(block) => in_block(&block.body),
        AstKind::Program(program) => in_block(&program.body),
        AstKind::ForStatement(statement) => {
            matches!(&statement.init, Some(ForStatementInit::VariableDeclaration(it))
                if it.declarations.iter().any(|it| pattern_binds(&it.id, name)))
        }
        AstKind::ForInStatement(statement) => {
            matches!(&statement.left, ForStatementLeft::VariableDeclaration(it)
                if it.declarations.iter().any(|it| pattern_binds(&it.id, name)))
        }
        AstKind::ForOfStatement(statement) => {
            matches!(&statement.left, ForStatementLeft::VariableDeclaration(it)
                if it.declarations.iter().any(|it| pattern_binds(&it.id, name)))
        }
        _ => false,
    }
}

enum Call {
    Fetch,
    Abort,
    Other,
}

/// Sorts a call into `fetch`, `abort` or neither. `run_once` calls it for every call.
fn call_kind<'a>(call: &'a CallExpression<'a>, ctx: &LintContext<'a>) -> Call {
    match unwrap_expression(&call.callee) {
        AstKind::IdentifierReference(name)
            if name.name == "fetch"
                && !ancestors(AstKind::CallExpression(call), ctx).any(|it| binds(it, "fetch")) =>
        {
            Call::Fetch
        }
        AstKind::StaticMemberExpression(member)
            if member.property.name == "fetch"
                && matches!(unwrap_expression(&member.object),
                    AstKind::IdentifierReference(object)
                        if matches!(object.name.as_str(), "window" | "globalThis" | "self")) =>
        {
            Call::Fetch
        }
        _ if callee_name(&call.callee) == Some("abort") => Call::Abort,
        _ => Call::Other,
    }
}

/// An object written in place, or the value of the variable that names it.
fn object_of<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> Option<AstKind<'a>> {
    let mut node = unwrap(node);
    if matches!(node, AstKind::IdentifierReference(_)) {
        node = unwrap(first_definition(node, ctx)?.value()?);
    }
    matches!(node, AstKind::ObjectExpression(_)).then_some(node)
}

/// Whether a key reads `signal`: `signal`, `"signal"`, `["signal"]` or `[`signal`]`.
fn is_signal_key(key: &PropertyKey) -> bool {
    match key {
        PropertyKey::StaticIdentifier(name) => name.name == "signal",
        PropertyKey::StaticStringLiteral(literal) => literal.value == "signal",
        _ => match key.as_expression().map(unwrap_expression) {
            Some(AstKind::StringLiteral(literal)) => literal.value == "signal",
            Some(AstKind::TemplateLiteral(template)) => {
                template.expressions.is_empty()
                    && template.quasis.first().is_some_and(|quasi| quasi.value.raw == "signal")
            }
            _ => false,
        },
    }
}

/// The value of the first `signal` property, which may sit in a spread object.
fn find_signal<'a>(object: AstKind<'a>) -> Option<AstKind<'a>> {
    let AstKind::ObjectExpression(object) = object else { return None };
    object.properties.iter().find_map(|property| match property {
        ObjectPropertyKind::ObjectProperty(property) => {
            is_signal_key(&property.key).then(|| AstKind::from_expression(&property.value))
        }
        ObjectPropertyKind::MethodProperty(property) => {
            is_signal_key(&property.key).then(|| AstKind::Function(&property.value))
        }
        ObjectPropertyKind::SpreadProperty(spread) => {
            find_signal(expression_kind(&spread.argument))
        }
    })
}

/// The controller that a signal belongs to, and whether it is a parameter.
///
/// A signal that a caller passes in is that caller's business to abort.
fn controller_of<'a>(signal: AstKind<'a>, ctx: &LintContext<'a>) -> Option<(AstKind<'a>, bool)> {
    let mut seen = FxHashSet::default();
    let mut node = unwrap(signal);
    loop {
        if let Some(member) = as_member(node) {
            return Some((member.object, false));
        }
        let AstKind::IdentifierReference(name) = node else { return None };
        if !seen.insert(name.node_id.get()) {
            return None;
        }
        let origin = first_definition(node, ctx)?.origin()?;
        let value = unwrap(origin);
        if let Some(member) = as_member(value) {
            return Some((member.object, false));
        }
        if is_function(origin) {
            return Some((node, true));
        }
        node = value;
    }
}

struct Request<'a> {
    span: Span,
    controller: Option<(AstKind<'a>, bool)>,
}

impl Rule for WebApiNoLeakedFetch {
    fn run_once<'a>(&self, ctx: &LintContext<'a>) {
        let text = ctx.source_text();
        if !text.contains("fetch") || !lazy_regex::regex!(r"use(?-u:\w)*Effect").is_match(text) {
            return;
        }
        let mut requests = Vec::new();
        let mut aborted = Vec::new();
        for node in ctx.nodes() {
            let AstKind::CallExpression(call) = node.kind() else { continue };
            match call_kind(call, ctx) {
                Call::Fetch => {
                    if !enclosing_function(node.kind(), ctx)
                        .is_some_and(|function| is_effect_setup(function, ctx))
                    {
                        continue;
                    }
                    let controller = argument(call, 1)
                        .and_then(|options| object_of(AstKind::from_expression(options), ctx))
                        .and_then(find_signal)
                        .and_then(|signal| controller_of(signal, ctx));
                    requests.push(Request { span: call.span, controller });
                }
                Call::Abort => {
                    if enclosing_effect_callback(node.kind(), ctx)
                        .is_some_and(|callback| is_effect_cleanup(callback, ctx))
                        && let Some(member) = as_member(unwrap_expression(&call.callee))
                    {
                        aborted.push(member.object);
                    }
                }
                Call::Other => {}
            }
        }
        for request in requests {
            let message = match request.controller {
                None => "A 'fetch' must be provided with an 'AbortController' for proper cleanup.",
                Some((_, true)) => continue,
                Some((controller, false))
                    if aborted.iter().any(|&it| is_same_assignment_target(it, controller, ctx)) =>
                {
                    continue;
                }
                Some(_) => {
                    "A 'fetch' started in effect must be aborted with 'AbortController.abort' in the cleanup function."
                }
            };
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(request.span));
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<WebApiNoLeakedFetch>();
}
