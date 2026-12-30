//! Helpers that several ESLint core parity rules share.

use oxc_ast::{AstKind, ast::FunctionType};
use oxc_parser::Kind;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        eslint_blocks::is_keyword_token,
        estree::nodes_at,
        estree_nodes::parent,
        scope_manager::{ScopeIndex, ScopeManager},
    },
};

/// Whether a name means something that the code never declares, such as a built-in.
///
/// Rules ask it where the original asks `variable && variable.identifiers.length === 0`. The scope
/// manager holds a configured global only if the file mentions it, so a missing one counts too.
pub fn is_undeclared_variable<'a>(
    ctx: &LintContext<'a>,
    scopes: &ScopeManager<'a>,
    scope: ScopeIndex,
    name: &str,
) -> bool {
    match scopes.variable_by_name(scope, name) {
        Some(variable) => scopes.variables[variable].identifiers.is_empty(),
        None => scopes.has_undeclared_global(name, ctx),
    }
}

/// `x => x` holds an `ExpressionStatement` in Oxc that ESTree does not have.
fn is_arrow_body_statement(statement: NodeId, ctx: &LintContext) -> bool {
    let body = ctx.nodes().parent_node(statement);
    matches!(body.kind(), AstKind::FunctionBody(_))
        && matches!(
            ctx.nodes().parent_kind(body.id()),
            AstKind::ArrowFunctionExpression(arrow) if arrow.is_expression()
        )
}

/// `astUtils.isStartOfExpressionStatement`, for fixes that add `(` in front of a node.
pub fn is_start_of_expression_statement(node: &AstNode, ctx: &LintContext) -> bool {
    let start = node.span().start;
    let mut current = node.id();
    while current != NodeId::ROOT {
        let around = parent(current, ctx);
        if around.span().start != start {
            break;
        }
        if matches!(around.kind(), AstKind::ExpressionStatement(_))
            && !is_arrow_body_statement(around.id(), ctx)
        {
            return true;
        }
        current = around.id();
    }
    false
}

/// `astUtils.needsPrecedingSemicolon`: whether `(` or `[` at `start` would join the line before.
///
/// Fixes call it before they put such a character at the start of a statement.
pub fn needs_preceding_semicolon(ctx: &LintContext, start: u32) -> bool {
    let source_code = ctx.source_code();
    let Some(token) = source_code.token_before(start) else { return false };
    let value = source_code.value(token);
    let kind = token.kind();
    if matches!(value, ":" | ";" | "{" | "=>" | "++" | "--") {
        return false;
    }
    let Some(node) = nodes_at(ctx, &[token.start()]).first().copied().flatten() else {
        return true;
    };
    let around = parent(node.id(), ctx);

    // A class field without a value needs none
    match around.kind() {
        AstKind::PropertyDefinition(property) if property.key.span() == node.span() => {
            return false;
        }
        AstKind::AccessorProperty(property) if property.key.span() == node.span() => return false,
        _ => {}
    }
    if value == "]"
        && matches!(node.kind(), AstKind::PropertyDefinition(_) | AstKind::AccessorProperty(_))
    {
        return false;
    }
    let is_import_equals = |kind| matches!(kind, AstKind::TSImportEqualsDeclaration(_));
    if matches!(node.kind(), AstKind::Function(function) if function.r#type == FunctionType::TSDeclareFunction)
        || is_import_equals(around.kind())
        || is_import_equals(parent(around.id(), ctx).kind())
        || is_in_type(node, ctx)
    {
        return false;
    }

    match kind {
        Kind::RParen => !matches!(
            node.kind(),
            AstKind::DoWhileStatement(_)
                | AstKind::ForInStatement(_)
                | AstKind::ForOfStatement(_)
                | AstKind::ForStatement(_)
                | AstKind::IfStatement(_)
                | AstKind::WhileStatement(_)
                | AstKind::WithStatement(_)
        ),
        Kind::RCurly => match node.kind() {
            AstKind::FunctionBody(_) => {
                let function = parent(node.id(), ctx);
                matches!(
                    function.kind(),
                    AstKind::Function(f) if f.r#type == FunctionType::FunctionExpression
                ) && !matches!(parent(function.id(), ctx).kind(), AstKind::MethodDefinition(_))
            }
            AstKind::ClassBody(_) => {
                matches!(around.kind(), AstKind::Class(class) if class.is_expression())
            }
            kind => matches!(kind, AstKind::ObjectExpression(_)),
        },
        Kind::Str => !matches!(
            around.kind(),
            AstKind::ExportAllDeclaration(_)
                | AstKind::ExportDeclaration(_)
                | AstKind::ExportFromDeclaration(_)
                | AstKind::ExportNamedDeclaration(_)
                | AstKind::ImportDeclaration(_)
        ),
        // `true`, `false` and `null` are neither identifiers nor keywords to espree
        Kind::True | Kind::False | Kind::Null => true,
        kind if kind == Kind::Ident || is_keyword_token(kind) => {
            match around.kind() {
                AstKind::VariableDeclarator(declarator) if declarator.init.is_none() => {
                    return false;
                }
                AstKind::BreakStatement(_) | AstKind::ContinueStatement(_) => return false,
                _ => {}
            }
            // A keyword that ends its own statement
            !matches!(
                (value, node.kind()),
                ("break", AstKind::BreakStatement(_))
                    | ("continue", AstKind::ContinueStatement(_))
                    | ("debugger", AstKind::DebuggerStatement(_))
                    | ("do", AstKind::DoWhileStatement(_))
                    | ("else", AstKind::IfStatement(_))
                    | ("return", AstKind::ReturnStatement(_))
                    | ("yield", AstKind::YieldExpression(_))
            )
        }
        _ => true,
    }
}

/// Whether a node is, or lies inside, the type annotation that ESLint's `isInType` looks for.
fn is_in_type(node: &AstNode, ctx: &LintContext) -> bool {
    let span: Span = node.span();
    std::iter::once(node.kind()).chain(ctx.nodes().ancestor_kinds(node.id())).any(|kind| {
        let annotation = match kind {
            AstKind::TSTypeAnnotation(_) | AstKind::TSTypeAliasDeclaration(_) => return true,
            AstKind::TSAsExpression(expression) => &expression.type_annotation,
            AstKind::TSSatisfiesExpression(expression) => &expression.type_annotation,
            _ => return false,
        };
        annotation.span().contains_inclusive(span)
    })
}
