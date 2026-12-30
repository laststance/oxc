use oxc_ast::{AstKind, ast::BindingPattern};
use oxc_span::{GetSpan, Span};

use crate::{AstNode, context::LintContext};

/// Finds the deepest ESTree node around each offset, like ESLint's `getNodeByRangeIndex`.
///
/// Rules call it for comments, which belong to no AST node. One pass over the AST answers all
/// offsets, so a file with many comments stays fast.
///
/// @param `offsets` - Offsets in ascending order.
pub fn nodes_at<'a, 'c>(ctx: &'c LintContext<'a>, offsets: &[u32]) -> Vec<Option<&'c AstNode<'a>>> {
    let mut found = vec![None; offsets.len()];
    if offsets.is_empty() {
        return found;
    }
    for node in ctx.nodes().iter() {
        let span = node.span();
        let from = offsets.partition_point(|offset| *offset < span.start);
        // A child comes after its parent, so the last match is the deepest
        for (offset, found) in offsets[from..].iter().zip(&mut found[from..]) {
            if *offset >= span.end {
                break;
            }
            *found = Some(node);
        }
    }
    offsets
        .iter()
        .zip(found)
        .map(|(offset, node)| node.map(|node| to_estree_node(ctx, node, *offset)))
        .collect()
}

/// Climbs out of nodes that ESTree does not have.
fn to_estree_node<'a, 'c>(
    ctx: &'c LintContext<'a>,
    node: &'c AstNode<'a>,
    offset: u32,
) -> &'c AstNode<'a> {
    let mut node = node;
    while matches!(
        node.kind(),
        AstKind::ParenthesizedExpression(_) | AstKind::FormalParameters(_) | AstKind::WithClause(_)
    ) {
        node = ctx.nodes().parent_node(node.id());
    }
    // Between a pattern and its type annotation, ESTree is still inside the pattern
    if let Some((pattern, annotation)) = annotated_pattern(node.kind())
        && (pattern.span().start..annotation.end).contains(&offset)
    {
        return ctx.nodes().get_node(pattern.node_id());
    }
    node
}

/// Pattern and type annotation, which Oxc keeps side by side and ESTree keeps in one node.
fn annotated_pattern<'a>(kind: AstKind<'a>) -> Option<(&'a BindingPattern<'a>, Span)> {
    let (pattern, annotation) = match kind {
        AstKind::VariableDeclarator(declarator) => (&declarator.id, &declarator.type_annotation),
        AstKind::FormalParameter(parameter) => (&parameter.pattern, &parameter.type_annotation),
        AstKind::CatchParameter(parameter) => (&parameter.pattern, &parameter.type_annotation),
        _ => return None,
    };
    annotation.as_ref().map(|annotation| (pattern, annotation.span))
}

/// Span of a node in ESTree, where a pattern reaches to the end of its type annotation.
pub fn estree_span<'a>(ctx: &LintContext<'a>, node: &AstNode<'a>) -> Span {
    let span = node.span();
    if !matches!(node.kind(), AstKind::ObjectPattern(_) | AstKind::ArrayPattern(_)) {
        return span;
    }
    annotated_pattern(ctx.nodes().parent_kind(node.id()))
        .map_or(span, |(_, annotation)| Span::new(span.start, annotation.end))
}
