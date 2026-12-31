//! Whether code that a fix puts at the start of a statement would join the line before.

use oxc_ast::{AstKind, ast::FunctionType};
use oxc_parser::{Kind, Token};
use oxc_semantic::{AstNode, NodeId};
use oxc_span::{GetSpan, Span};

use super::estree_nodes::{nodes_at, parent};
use crate::context::LintContext;

/// `x => x` holds an `ExpressionStatement` in Oxc that ESTree does not have.
pub fn is_arrow_body_statement(statement: NodeId, ctx: &LintContext) -> bool {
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

/// Whether no `;` belongs behind this punctuator, because nothing can go on after it.
pub fn ends_statement(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::Colon | Kind::Semicolon | Kind::LCurly | Kind::Arrow | Kind::Plus2 | Kind::Minus2
    )
}

/// Whether a `;` has to come before a `(` or `[` that a fix puts in front of the node,
/// `astUtils.needsPrecedingSemicolon`.
///
/// Without it the line before would go on. typescript-eslint has an older copy, see
/// `typescript::needs_preceding_semicolon`.
pub fn needs_preceding_semicolon(span: Span, ctx: &LintContext) -> bool {
    let Some(token) = ctx.source_code().token_before(span.start) else { return false };
    if ends_statement(token.kind()) {
        return false;
    }
    let Some(previous) = nodes_at(ctx, &[token.start()])[0] else { return true };
    let around = parent(previous.id(), ctx);
    // An `abstract` field is another node in ESTree, which the original does not think of
    let key_of_field = |kind: AstKind| match kind {
        AstKind::PropertyDefinition(property) if !property.r#type.is_abstract() => {
            Some(property.key.span())
        }
        AstKind::AccessorProperty(property) if !property.r#type.is_abstract() => {
            Some(property.key.span())
        }
        _ => None,
    };
    // Class fields without a value end by themselves
    if key_of_field(around.kind()) == Some(previous.span())
        || (token.kind() == Kind::RBrack && key_of_field(previous.kind()).is_some())
    {
        return false;
    }
    if matches!(previous.kind(), AstKind::Function(function) if function.r#type == FunctionType::TSDeclareFunction)
        || matches!(around.kind(), AstKind::TSImportEqualsDeclaration(_))
        || matches!(parent(around.id(), ctx).kind(), AstKind::TSImportEqualsDeclaration(_))
        || is_in_type(previous, ctx)
        || matches!(around.kind(), AstKind::VariableDeclarator(declarator) if declarator.init.is_none())
            && token.kind().is_identifier_name()
    {
        return false;
    }
    can_go_on_after(token, previous, ctx)
}

/// Whether an expression that ends with this token could go on in the next line.
///
/// Both versions of `needsPrecedingSemicolon` end with it, ESLint's and the one of typescript-eslint.
///
/// @param `node` - The deepest node at the token, `sourceCode.getNodeByRangeIndex`.
pub fn can_go_on_after(token: &Token, node: &AstNode, ctx: &LintContext) -> bool {
    let around = parent(node.id(), ctx);
    match token.kind() {
        // `if (a)` and the like end there, a call does not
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
            // Only the body of a `function` expression that is not a method of a class
            AstKind::FunctionBody(_) => {
                matches!(around.kind(), AstKind::Function(function) if function.is_expression())
                    && !matches!(parent(around.id(), ctx).kind(), AstKind::MethodDefinition(_))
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
                | AstKind::ExportNamedDeclaration(_)
                | AstKind::ExportFromDeclaration(_)
                | AstKind::ImportDeclaration(_)
        ),
        kind if kind.is_identifier_name() => {
            !matches!(around.kind(), AstKind::BreakStatement(_) | AstKind::ContinueStatement(_))
                // A keyword that ends its own statement, such as `return`
                && !matches!(
                    (kind, node.kind()),
                    (Kind::Break, AstKind::BreakStatement(_))
                        | (Kind::Continue, AstKind::ContinueStatement(_))
                        | (Kind::Debugger, AstKind::DebuggerStatement(_))
                        | (Kind::Do, AstKind::DoWhileStatement(_))
                        | (Kind::Else, AstKind::IfStatement(_))
                        | (Kind::Return, AstKind::ReturnStatement(_))
                        | (Kind::Yield, AstKind::YieldExpression(_))
                )
        }
        _ => true,
    }
}

/// Whether the node is a TypeScript type, or part of one.
fn is_in_type(node: &AstNode, ctx: &LintContext) -> bool {
    if matches!(
        node.kind(),
        AstKind::TSAsExpression(_)
            | AstKind::TSSatisfiesExpression(_)
            | AstKind::TSTypeAliasDeclaration(_)
            | AstKind::TSTypeAnnotation(_)
    ) {
        return true;
    }
    let mut child = node.span();
    ctx.nodes().ancestors(node.id()).any(|around| {
        // Only the type of these nodes, not their value
        let annotation = match around.kind() {
            AstKind::TSAsExpression(it) => Some(it.type_annotation.span()),
            AstKind::TSSatisfiesExpression(it) => Some(it.type_annotation.span()),
            AstKind::TSTypeAliasDeclaration(it) => Some(it.type_annotation.span()),
            AstKind::TSTypeAnnotation(it) => Some(it.type_annotation.span()),
            _ => None,
        };
        let is_type = annotation == Some(child);
        child = around.span();
        is_type
    })
}
