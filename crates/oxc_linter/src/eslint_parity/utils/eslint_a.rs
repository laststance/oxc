//! Helpers that the ESLint core rules of `rules/eslint/` share.
//!
//! They mirror `eslint/lib/rules/utils/ast-utils.js` and `SourceCode`, for Oxc trees.

use oxc_ast::{AstKind, ast::*};
use oxc_parser::{Kind, Token};
use oxc_semantic::{AstNode, NodeId};
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        ast_utils::static_string_value, estree::nodes_at, estree_nodes::parent,
        scope_manager::ScopeManager,
    },
};

/// Whether an identifier reads a global that the code does not declare.
///
/// Rules call it where the original calls `sourceCode.isGlobalReference(node)`.
///
/// @param `node` - The `IdentifierReference`.
pub fn is_global_reference(scopes: &ScopeManager, name: &str, node: NodeId) -> bool {
    scopes.variable_in(ScopeManager::GLOBAL, name).is_some_and(|variable| {
        let variable = &scopes.variables[variable];
        variable.defs.is_empty()
            && variable
                .references
                .iter()
                .any(|reference| scopes.references[*reference].identifier.node == node)
    })
}

/// The member expression that a node is, also inside of parentheses or an optional chain.
///
/// Rules call it where the original calls `astUtils.skipChainExpression` before it looks for a
/// `MemberExpression`.
pub fn skip_chain_to_member<'e, 'a>(
    expression: &'e Expression<'a>,
) -> Option<&'e MemberExpression<'a>> {
    match expression.without_parentheses() {
        Expression::ChainExpression(chain) => chain.expression.as_member_expression(),
        expression => expression.as_member_expression(),
    }
}

/// Name of the property that a member expression reads, `astUtils.getStaticPropertyName`.
///
/// `None` if only running the code can tell, and for `a.#b`.
pub fn static_member_name(member: &MemberExpression) -> Option<String> {
    match member {
        MemberExpression::ComputedMemberExpression(member) => {
            static_string_value(&member.expression)
        }
        MemberExpression::StaticMemberExpression(member) => Some(member.property.name.to_string()),
        MemberExpression::PrivateFieldExpression(_) => None,
    }
}

/// Whether a statement starts where the node starts, `astUtils.isStartOfExpressionStatement`.
///
/// Fixes call it before they put a parenthesis in front of a node.
pub fn is_start_of_expression_statement(node: &AstNode, ctx: &LintContext) -> bool {
    let start = node.span().start;
    ctx.nodes()
        .ancestors(node.id())
        .take_while(|ancestor| ancestor.span().start == start)
        .any(|ancestor| matches!(ancestor.kind(), AstKind::ExpressionStatement(_)))
}

/// Whether a `;` has to come before a `(` or `[` that a fix puts in front of the node,
/// `astUtils.needsPrecedingSemicolon`.
///
/// Without it the line before would go on.
pub fn needs_preceding_semicolon(span: Span, ctx: &LintContext) -> bool {
    let source_code = ctx.source_code();
    let Some(token) = source_code.token_before(span.start) else { return false };
    let text = source_code.value(token);
    if matches!(text, ":" | ";" | "{" | "=>" | "++" | "--") {
        return false;
    }
    let Some(previous) = nodes_at(ctx, &[token.start()])[0] else { return true };
    let around = parent(previous.id(), ctx);
    let key = match around.kind() {
        AstKind::PropertyDefinition(property) => Some(property.key.span()),
        AstKind::AccessorProperty(property) => Some(property.key.span()),
        _ => None,
    };
    // Class fields without a value end by themselves
    if key == Some(previous.span())
        || (text == "]"
            && matches!(
                previous.kind(),
                AstKind::PropertyDefinition(_) | AstKind::AccessorProperty(_)
            ))
    {
        return false;
    }
    if matches!(previous.kind(), AstKind::Function(function) if function.body.is_none())
        || matches!(around.kind(), AstKind::TSImportEqualsDeclaration(_))
        || matches!(parent(around.id(), ctx).kind(), AstKind::TSImportEqualsDeclaration(_))
        || is_in_type(previous, ctx)
    {
        return false;
    }
    match text {
        ")" => !matches!(
            previous.kind(),
            AstKind::DoWhileStatement(_)
                | AstKind::ForInStatement(_)
                | AstKind::ForOfStatement(_)
                | AstKind::ForStatement(_)
                | AstKind::IfStatement(_)
                | AstKind::WhileStatement(_)
                | AstKind::WithStatement(_)
        ),
        "}" => match previous.kind() {
            // Only the body of a `function` expression that is not a method of a class
            AstKind::FunctionBody(_) => {
                matches!(around.kind(), AstKind::Function(function) if function.is_expression())
                    && !matches!(parent(around.id(), ctx).kind(), AstKind::MethodDefinition(_))
            }
            AstKind::ClassBody(_) => {
                matches!(around.kind(), AstKind::Class(class) if class.is_expression())
            }
            AstKind::ObjectExpression(_) => true,
            _ => false,
        },
        _ if is_identifier_or_keyword(token, text) => {
            if matches!(around.kind(), AstKind::VariableDeclarator(declarator) if declarator.init.is_none())
                || matches!(
                    around.kind(),
                    AstKind::BreakStatement(_) | AstKind::ContinueStatement(_)
                )
            {
                return false;
            }
            // A keyword that ends its own statement, such as `return`
            !matches!(
                (text, previous.kind()),
                ("break", AstKind::BreakStatement(_))
                    | ("continue", AstKind::ContinueStatement(_))
                    | ("debugger", AstKind::DebuggerStatement(_))
                    | ("do", AstKind::DoWhileStatement(_))
                    | ("else", AstKind::IfStatement(_))
                    | ("return", AstKind::ReturnStatement(_))
                    | ("yield", AstKind::YieldExpression(_))
            )
        }
        _ if token.kind() == Kind::Str => !matches!(
            around.kind(),
            AstKind::ExportAllDeclaration(_)
                | AstKind::ExportDeclaration(_)
                | AstKind::ExportNamedDeclaration(_)
                | AstKind::ExportFromDeclaration(_)
                | AstKind::ImportDeclaration(_)
        ),
        _ => true,
    }
}

/// Whether espree would call the token an `Identifier` or a `Keyword`.
fn is_identifier_or_keyword(token: &Token, text: &str) -> bool {
    !matches!(text, "true" | "false" | "null")
        && token.kind() != Kind::PrivateIdentifier
        && text
            .starts_with(|first: char| first.is_alphabetic() || matches!(first, '_' | '$' | '\\'))
}

/// Whether the node is a TypeScript type, or part of one.
fn is_in_type(node: &AstNode, ctx: &LintContext) -> bool {
    std::iter::once(node.kind()).chain(ctx.nodes().ancestors(node.id()).map(AstNode::kind)).any(
        |kind| {
            matches!(
                kind,
                AstKind::TSAsExpression(_)
                    | AstKind::TSSatisfiesExpression(_)
                    | AstKind::TSTypeAliasDeclaration(_)
                    | AstKind::TSTypeAnnotation(_)
            )
        },
    )
}
