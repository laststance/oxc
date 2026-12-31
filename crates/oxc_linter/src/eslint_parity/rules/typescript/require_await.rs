use rustc_hash::FxHashMap;

use oxc_ast::{AstKind, ast::*};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::{Kind, Token};
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_type_aware::{ast::Node, checker::Type, core::P};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        ast_utils::upper_case_first,
        automatic_semicolons::is_start_of_expression_statement,
        ts_api_utils::{get_well_known_symbol_property_of_type, is_thenable_type},
        typescript::{
            FunctionNode, eslint_utils_function_name, function_head_loc, get_parent_function_node,
            needs_preceding_semicolon, unparenthesized,
        },
    },
    fixer::RuleFixer,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct RequireAwait;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows async functions that contain no `await` and return no promise.
    ///
    /// ### Why is this bad?
    ///
    /// Such a function wraps its result in a promise for no reason, and its callers have to wait for
    /// it. Most often it is left over from a change.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// async function returnNumber() {
    ///   return 1;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// function returnNumber() {
    ///   return 1;
    /// }
    ///
    /// async function returnsPromise() {
    ///   return Promise.resolve(1);
    /// }
    /// ```
    RequireAwait,
    typescript,
    pedantic,
    suggestion,
    tokens,
    types,
    version = "1.100.0",
    short_description =
        "Disallow async functions which do not return promises and have no `await` expression.",
);

#[derive(Default)]
struct ScopeInfo {
    has_await: bool,
    /// A generator that yields promises, or the values of another async iterable.
    is_async_yield: bool,
}

impl Rule for RequireAwait {
    fn run_once(&self, ctx: &LintContext<'_>) {
        let mut scopes: FxHashMap<NodeId, ScopeInfo> = FxHashMap::default();
        for node in ctx.nodes() {
            let is_awaiting = match node.kind() {
                AstKind::AwaitExpression(_) => true,
                AstKind::ForOfStatement(it) => it.r#await,
                AstKind::VariableDeclaration(it) => it.kind == VariableDeclarationKind::AwaitUsing,
                AstKind::ReturnStatement(it) => {
                    let Some(function) = get_parent_function_node(node.id(), ctx) else { continue };
                    it.argument.is_some() && function.is_async() && {
                        let node = ctx.types().ts_node(node.kind());
                        node.expression().is_some_and(|value| is_thenable(value, ctx))
                    }
                }
                AstKind::ArrowFunctionExpression(it) if it.r#async => {
                    if has_thenable_child(it, ctx) {
                        scopes.entry(node.id()).or_default().has_await = true;
                    }
                    continue;
                }
                AstKind::YieldExpression(it) => {
                    let function = get_parent_function_node(node.id(), ctx);
                    if let Some(function) = function
                        && function.is_generator()
                        && is_async_yield(it, ctx)
                    {
                        let scope = scopes.entry(function.kind().node_id()).or_default();
                        scope.is_async_yield = true;
                    }
                    continue;
                }
                _ => continue,
            };
            if is_awaiting && let Some(function) = get_parent_function_node(node.id(), ctx) {
                scopes.entry(function.kind().node_id()).or_default().has_await = true;
            }
        }
        for node in ctx.nodes() {
            let Some(function) = FunctionNode::of(node.kind()) else { continue };
            let scope = scopes.remove(&node.id()).unwrap_or_default();
            let is_waiting = scope.has_await || function.is_generator() && scope.is_async_yield;
            if function.is_async() && !is_waiting && !is_empty_function(function) {
                report(function, ctx);
            }
        }
    }
}

fn is_empty_function(function: FunctionNode<'_>) -> bool {
    let body = match function {
        FunctionNode::Function(it) => it.body.as_deref(),
        FunctionNode::Arrow(it) => match &it.body {
            ArrowFunctionBody::FunctionBody(body) => Some(&**body),
            _ => None,
        },
    };
    body.is_some_and(FunctionBody::is_empty)
}

fn is_thenable(node: P<Node>, ctx: &LintContext<'_>) -> bool {
    let mut checker = ctx.types().checker();
    let ty = checker.get_type_at_location(node);
    is_thenable_type(&mut checker, node, ty)
}

/// Whether the body of an arrow function is a promise. The original looks at each child, so a
/// parameter that is a promise counts too.
fn has_thenable_child<'a>(
    function: &'a ArrowFunctionExpression<'a>,
    ctx: &LintContext<'a>,
) -> bool {
    let types = ctx.types();
    let body = function.body.as_expression().map(unparenthesized);
    if let Some(body) = body
        && !matches!(body, Expression::AwaitExpression(_))
        && is_thenable(types.ts_expression(body), ctx)
    {
        return true;
    }
    function.params.items.iter().any(|parameter| {
        let node = if parameter.initializer.is_some() {
            AstKind::FormalParameter(parameter)
        } else {
            match &parameter.pattern {
                BindingPattern::BindingIdentifier(it) => AstKind::BindingIdentifier(it),
                BindingPattern::ObjectPattern(it) => AstKind::ObjectPattern(it),
                BindingPattern::ArrayPattern(it) => AstKind::ArrayPattern(it),
                BindingPattern::AssignmentPattern(it) => AstKind::AssignmentPattern(it),
            }
        };
        is_thenable(types.ts_node(node), ctx)
    }) || function
        .params
        .rest
        .as_ref()
        .is_some_and(|rest| is_thenable(types.ts_node(AstKind::FormalParameterRest(rest)), ctx))
}

fn is_async_yield<'a>(expression: &'a YieldExpression<'a>, ctx: &LintContext<'a>) -> bool {
    fn has_async_iterator(ty: P<Type>, ctx: &LintContext<'_>) -> bool {
        if ty.is_union() || ty.is_intersection() {
            return ty.types().iter().any(|part| has_async_iterator(*part, ctx));
        }
        let mut checker = ctx.types().checker();
        get_well_known_symbol_property_of_type(&mut checker, ty, "asyncIterator").is_some()
    }
    let Some(argument) = expression.argument.as_ref().map(unparenthesized) else { return false };
    if argument.is_literal() {
        return false;
    }
    if expression.delegate {
        has_async_iterator(ctx.types().type_of(argument), ctx)
    } else {
        is_thenable(ctx.types().ts_expression(argument), ctx)
    }
}

fn report<'a>(function: FunctionNode<'a>, ctx: &LintContext<'a>) {
    let node = ctx.nodes().get_node(function.kind().node_id());
    let name = upper_case_first(&eslint_utils_function_name(node, ctx));
    let diagnostic = OxcDiagnostic::warn(format!("{name} has no 'await' expression."))
        .with_label(function_head_loc(node, ctx));
    let source = ctx.source_code();

    // The keyword of a method lies outside of the function itself
    let parent = ctx.nodes().parent_node(function.kind().node_id());
    let is_method = matches!(parent.kind(), AstKind::MethodDefinition(_));
    let holder = if is_method
        || matches!(parent.kind(), AstKind::ObjectMethodProperty(it)
            if it.kind == ObjectMethodKind::Method)
    {
        parent.kind()
    } else {
        function.kind()
    };
    let is_async = |token: &&Token| source.value(token) == "async";
    let Some(keyword) = source.tokens_in(holder.span()).iter().find(is_async) else {
        return ctx.diagnostic(diagnostic);
    };
    let end = source.token_or_comment_after(keyword.end()).map_or(keyword.end(), |next| next.start);

    // Without the keyword `[` or `(` could join the line before
    let needs_semicolon = source
        .token_after(keyword.end())
        .is_some_and(|next| matches!(next.kind(), Kind::LBrack | Kind::LParen))
        && (is_method
            || is_start_of_expression_statement(ctx.nodes().get_node(holder.node_id()), ctx))
        && needs_preceding_semicolon(holder.span(), ctx);
    let mut changes =
        vec![(Span::new(keyword.start(), end), if needs_semicolon { ";" } else { "" })];

    // `Promise<T>` becomes `T`, and `AsyncGenerator<T>` becomes `Generator<T>`
    if let Some(annotation) = function.return_type()
        && let TSType::TSTypeReference(reference) =
            annotation.type_annotation.without_parenthesized()
        && let TSTypeName::IdentifierReference(name) = &reference.type_name
    {
        if function.is_generator() {
            if name.name == "AsyncGenerator" {
                changes.push((name.span, "Generator"));
            }
        } else if name.name == "Promise"
            && let Some(arguments) = &reference.type_arguments
        {
            changes.push((Span::new(name.span.start, arguments.span.start + 1), ""));
            changes.push((Span::new(arguments.span.end - 1, arguments.span.end), ""));
        }
    }

    let fixer = RuleFixer::new(crate::fixer::FixKind::Suggestion, ctx).for_multifix();
    let mut fixes = fixer.new_fix_with_capacity(changes.len());
    for (span, text) in changes {
        fixes.push(fixer.replace(span, text));
    }
    ctx.diagnostic_with_suggestions(diagnostic, [fixes.with_message("Remove 'async'.")]);
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<RequireAwait>();
}
