use oxc_ast::AstKind;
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
    loop {
        match node.kind() {
            AstKind::ParenthesizedExpression(_)
            | AstKind::FormalParameters(_)
            | AstKind::WithClause(_) => node = ctx.nodes().parent_node(node.id()),
            // The offset lies between a pattern and its type annotation, which ESTree puts
            // inside the pattern
            AstKind::FormalParameter(_)
            | AstKind::CatchParameter(_)
            | AstKind::VariableDeclarator(_) => {
                let pattern = match node.kind() {
                    AstKind::FormalParameter(parameter) => &parameter.pattern,
                    AstKind::CatchParameter(parameter) => &parameter.pattern,
                    AstKind::VariableDeclarator(declarator) => &declarator.id,
                    _ => unreachable!(),
                };
                let start = pattern.span().start;
                let is_inside = annotation_of(node.kind())
                    .is_some_and(|annotation| (start..annotation.end).contains(&offset));
                return if is_inside {
                    ctx.nodes()
                        .iter()
                        .skip(node.id().index() + 1)
                        .find(|child| child.span() == pattern.span())
                        .unwrap_or(node)
                } else {
                    node
                };
            }
            _ => return node,
        }
    }
}

fn annotation_of(kind: AstKind) -> Option<Span> {
    match kind {
        AstKind::VariableDeclarator(declarator) => declarator.type_annotation.as_ref(),
        AstKind::FormalParameter(parameter) => parameter.type_annotation.as_ref(),
        AstKind::CatchParameter(parameter) => parameter.type_annotation.as_ref(),
        _ => None,
    }
    .map(|annotation| annotation.span)
}

/// Span of a node in ESTree, where a pattern reaches to the end of its type annotation.
pub fn estree_span<'a>(ctx: &LintContext<'a>, node: &AstNode<'a>) -> Span {
    let span = node.span();
    if !matches!(node.kind(), AstKind::ObjectPattern(_) | AstKind::ArrayPattern(_)) {
        return span;
    }
    annotation_of(ctx.nodes().parent_kind(node.id()))
        .map_or(span, |annotation| Span::new(span.start, annotation.end))
}
