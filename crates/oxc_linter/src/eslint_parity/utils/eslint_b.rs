//! Helpers that several ESLint core parity rules share.

use std::borrow::Cow;

use oxc_ast::{
    AstKind,
    ast::{FunctionType, IdentifierReference, MemberExpression},
};
use oxc_parser::Kind;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::SourceCode,
    eslint_parity::utils::{
        ast_utils::static_string_value,
        eslint_blocks::is_keyword_token,
        estree::nodes_at,
        estree_nodes::parent,
        scope_manager::{Reference, ScopeIndex, ScopeManager, VariableIndex},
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

/// `astUtils.getModifyingReferences`: the writes that change a variable after its declaration.
///
/// The `no-*-assign` rules report each of them.
pub fn modifying_references<'m, 'a>(
    scopes: &'m ScopeManager<'a>,
    variable: VariableIndex,
) -> impl Iterator<Item = &'m Reference<'a>> {
    // `[a = 1] = []` writes twice to one identifier
    let mut previous = None;
    scopes.variables[variable].references.iter().filter_map(move |index| {
        let reference = &scopes.references[*index];
        let node = reference.identifier.node;
        let is_new = previous.replace(node) != Some(node);
        (is_new && reference.is_write && !reference.is_init).then_some(reference)
    })
}

/// `astUtils.equalTokens`: whether two ranges hold the same tokens. Spaces and comments can differ.
pub fn equal_tokens(source_code: &SourceCode, left: Span, right: Span) -> bool {
    let left = source_code.tokens_in(left);
    let right = source_code.tokens_in(right);
    left.len() == right.len()
        && left.iter().zip(right).all(|(left, right)| {
            left.kind() == right.kind() && {
                let (left, right) = (source_code.value(left), source_code.value(right));
                // A string keeps its quotes and escapes, a name does not
                left == right || unescape_name(left) == unescape_name(right)
            }
        })
}

/// A name as espree gives it, where `\u0061` is `a`. Other tokens keep their text.
fn unescape_name(text: &str) -> Cow<'_, str> {
    let is_name = text
        .starts_with(|c: char| c == '\\' || c == '#' || c.is_alphabetic() || c == '_' || c == '$');
    if !is_name || !text.contains('\\') {
        return Cow::Borrowed(text);
    }
    let mut name = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, escape)) = rest.split_once("\\u") {
        name.push_str(before);
        let (digits, after) = match escape.strip_prefix('{').and_then(|e| e.split_once('}')) {
            Some(braced) => braced,
            None => escape.split_at(escape.len().min(4)),
        };
        name.extend(u32::from_str_radix(digits, 16).ok().and_then(char::from_u32));
        rest = after;
    }
    name.push_str(rest);
    Cow::Owned(name)
}

/// Whether a statement stands where a list of statements can, `STATEMENT_LIST_PARENTS`.
///
/// Only there a fix can remove it or add one next to it.
pub fn is_in_statement_list(statement: NodeId, ctx: &LintContext) -> bool {
    match ctx.nodes().parent_kind(statement) {
        AstKind::Program(_)
        | AstKind::BlockStatement(_)
        | AstKind::StaticBlock(_)
        | AstKind::SwitchCase(_) => true,
        AstKind::FunctionBody(_) => !is_arrow_body_statement(statement, ctx),
        _ => false,
    }
}

/// ESLint's `sourceCode.isGlobalReference`: the name means a global that the code never declares,
/// and the config knows it.
pub fn is_global_reference(identifier: &IdentifierReference, ctx: &LintContext) -> bool {
    let scopes = ctx.scope_manager();
    scopes.variable_in(ScopeManager::GLOBAL, &identifier.name).is_some_and(|variable| {
        let variable = &scopes.variables[variable];
        variable.defs.is_empty()
            && variable
                .references
                .iter()
                .any(|reference| scopes.references[*reference].identifier.span == identifier.span)
    })
}

/// `astUtils.getStaticPropertyName` for a member expression, also for `a[("b")]`.
pub fn static_member_name(member: &MemberExpression) -> Option<String> {
    match member {
        MemberExpression::StaticMemberExpression(member) => Some(member.property.name.to_string()),
        MemberExpression::ComputedMemberExpression(member) => {
            static_string_value(&member.expression)
        }
        MemberExpression::PrivateFieldExpression(_) => None,
    }
}
