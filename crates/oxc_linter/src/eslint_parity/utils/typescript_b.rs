//! Helpers that the ports in this half of `@typescript-eslint/eslint-plugin` share.

use cow_utils::CowUtils;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::Expression};
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::UnaryOperator;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{ast_utils::static_string_value, ecma_regex::EcmaRegex},
};

/// Closest node around `node` that ESTree also has, so not a pair of parentheses around a value or
/// a type.
///
/// Rules call it wherever the original reads `node.parent`.
pub fn estree_parent<'c, 'a>(node: NodeId, ctx: &'c LintContext<'a>) -> &'c AstNode<'a> {
    let mut parent = ctx.nodes().parent_node(node);
    while matches!(
        parent.kind(),
        AstKind::ParenthesizedExpression(_) | AstKind::TSParenthesizedType(_)
    ) {
        parent = ctx.nodes().parent_node(parent.id());
    }
    parent
}

/// `isDefinitionFile` of the plugin.
///
/// Rules that leave `.d.ts` files alone call it once per file or per report.
pub fn is_definition_file(ctx: &LintContext) -> bool {
    let path = ctx.file_path().to_string_lossy();
    let name = path.cow_to_ascii_lowercase();
    [".d.ts", ".d.cts", ".d.mts"].iter().any(|extension| name.ends_with(extension))
        || name.strip_suffix(".ts").is_some_and(|stem| stem.contains(".d."))
}

/// `isAssignee` of the plugin: whether something writes to this expression.
///
/// `no-non-null-assertion` calls it for the member that follows a `!`.
pub fn is_assignee(node: NodeId, ctx: &LintContext) -> bool {
    let span = ctx.nodes().get_node(node).span();
    let parent = estree_parent(node, ctx);
    match parent.kind() {
        AstKind::AssignmentExpression(assignment) => assignment.left.span() == span,
        AstKind::UnaryExpression(unary) => unary.operator == UnaryOperator::Delete,
        AstKind::UpdateExpression(_)
        | AstKind::ArrayAssignmentTarget(_)
        | AstKind::AssignmentTargetRest(_) => true,
        AstKind::AssignmentTargetWithDefault(target) => target.binding.span() == span,
        AstKind::AssignmentTargetPropertyProperty(property) => property.binding.span() == span,
        AstKind::ForInStatement(statement) => statement.left.span() == span,
        AstKind::ForOfStatement(statement) => statement.left.span() == span,
        AstKind::ChainExpression(_)
        | AstKind::TSNonNullExpression(_)
        | AstKind::TSAsExpression(_)
        | AstKind::TSTypeAssertion(_)
        | AstKind::TSSatisfiesExpression(_) => is_assignee(parent.id(), ctx),
        _ => false,
    }
}

/// Span of a binding with its type annotation, which ESTree keeps in one node.
///
/// @param `annotation` - Span of the annotation that Oxc keeps next to the binding.
pub fn with_annotation(binding: Span, annotation: Option<Span>) -> Span {
    annotation.map_or(binding, |annotation| Span::new(binding.start, annotation.end))
}

/// ESLint's `isReferenceToGlobalFunction` for a name in a type: whether no code declares it.
///
/// `no-unsafe-function-type` and `no-wrapper-object-types` call it for a built-in type name.
///
/// @param `span` - The name itself, inside the node with id `node`.
pub fn is_global_type_name(span: Span, node: NodeId, ctx: &LintContext) -> bool {
    let manager = ctx.scope_manager();
    let mut scope = Some(manager.scope_of(node, ctx));
    while let Some(current) = scope {
        let current = &manager.scopes[current];
        let found = current
            .references
            .iter()
            .find(|reference| manager.references[**reference].identifier.span == span);
        if let Some(reference) = found {
            return manager.references[*reference]
                .resolved
                .is_none_or(|variable| manager.variables[variable].defs.is_empty());
        }
        scope = current.upper;
    }
    true
}

/// Whether a call or an import names a module that the `allow` option of a rule lets through.
///
/// `no-var-requires` and `no-require-imports` call it with the first argument of `require`.
pub fn is_allowed_module(path: &Expression, allow: &[EcmaRegex]) -> bool {
    !allow.is_empty()
        && matches!(path, Expression::StringLiteral(_) | Expression::TemplateLiteral(_))
        && static_string_value(path)
            .is_some_and(|text| allow.iter().any(|pattern| pattern.is_match(&text)))
}

/// Reads a list of patterns with the `u` flag, for `#[serde(deserialize_with)]`.
pub fn deserialize_patterns<'de, D>(deserializer: D) -> Result<Vec<EcmaRegex>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Vec::<String>::deserialize(deserializer)?
        .iter()
        .map(|pattern| EcmaRegex::new(pattern, "u").map_err(serde::de::Error::custom))
        .collect()
}

/// Whether the name stands after `typeof` in a type, also as `typeof name.member`.
///
/// `no-use-before-define` and `no-unused-vars` call it for a reference.
pub fn is_in_type_query(node: NodeId, ctx: &LintContext) -> bool {
    is_in(node, ctx, |kind| matches!(kind, AstKind::TSTypeQuery(_)))
}

/// Whether the name is what a type predicate is about, as in `name is string`.
pub fn is_in_type_predicate(node: NodeId, ctx: &LintContext) -> bool {
    is_in(node, ctx, |kind| matches!(kind, AstKind::TSTypePredicate(_)))
}

/// Looks at the first node around that is no part of a dotted name.
fn is_in(node: NodeId, ctx: &LintContext, is_wanted: impl Fn(AstKind) -> bool) -> bool {
    ctx.nodes()
        .ancestor_kinds(node)
        .find(|kind| !matches!(kind, AstKind::TSQualifiedName(_)))
        .is_some_and(is_wanted)
}
