use oxc_ast::{
    AstKind,
    ast::{BindingPattern, TSTypeAnnotation},
};
use oxc_parser::Kind;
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
    let decorators = decorators_before_export(ctx);
    offsets
        .iter()
        .zip(found)
        .map(|(offset, node)| {
            let outside = decorators
                .iter()
                .find(|(span, _)| span.start <= *offset && *offset < span.end)
                .map(|(_, around)| *around);
            outside.or_else(|| node.map(|node| to_estree_node(ctx, node, *offset)))
        })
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

/// Decorators in front of an export, as in `@decorator() export class A {}`, with the node around the
/// export.
///
/// In ESTree both the export and the class start behind such a decorator, so nothing inside of it is
/// found by its place in the text. The rule has to be declared with `tokens`.
pub fn decorators_before_export<'a, 'c>(ctx: &'c LintContext<'a>) -> Vec<(Span, &'c AstNode<'a>)> {
    let nodes = ctx.nodes();
    let mut found = vec![];
    for node in nodes {
        let AstKind::Decorator(decorator) = node.kind() else { continue };
        let export = nodes.parent_node(nodes.parent_id(node.id()));
        if !matches!(
            export.kind(),
            AstKind::ExportDeclaration(_) | AstKind::ExportDefaultDeclaration(_)
        ) {
            continue;
        }
        // `export @decorator() class A {}` has the keyword in front
        let is_before = ctx
            .source_code()
            .tokens_in(export.span())
            .iter()
            .find(|token| token.kind() == Kind::Export)
            .is_some_and(|keyword| decorator.span.end <= keyword.start());
        if is_before {
            found.push((decorator.span, nodes.parent_node(export.id())));
        }
    }
    found
}

/// Pattern and type annotation, which Oxc keeps side by side and ESTree keeps in one node.
fn annotated_pattern(kind: AstKind<'_>) -> Option<(&BindingPattern<'_>, Span)> {
    let (pattern, annotation) = match kind {
        AstKind::VariableDeclarator(declarator) => (&declarator.id, &declarator.type_annotation),
        AstKind::FormalParameter(parameter) => (&parameter.pattern, &parameter.type_annotation),
        AstKind::CatchParameter(parameter) => (&parameter.pattern, &parameter.type_annotation),
        _ => return None,
    };
    annotation.as_ref().map(|annotation| (pattern, annotation.span))
}

/// Span of a declared name or pattern together with its type annotation, for code that has the parent.
pub fn annotated_span(
    pattern: &BindingPattern<'_>,
    annotation: Option<&TSTypeAnnotation<'_>>,
) -> Span {
    let span = pattern.span();
    annotation.map_or(span, |annotation| span.merge(annotation.span))
}

/// Span of a node in ESTree, where a name or pattern reaches to the end of its type annotation.
///
/// `a?: string` is one `Identifier` in ESTree. Use this for every report on a declared name or a
/// parameter. The spans that `ctx.scope_manager()` gives already count that way.
pub fn estree_span<'a>(ctx: &LintContext<'a>, node: &AstNode<'a>) -> Span {
    let span = node.span();
    if !matches!(
        node.kind(),
        AstKind::ObjectPattern(_) | AstKind::ArrayPattern(_) | AstKind::BindingIdentifier(_)
    ) {
        return span;
    }
    let parent = ctx.nodes().parent_kind(node.id());
    let end = match (annotated_pattern(parent), parent) {
        (Some((_, annotation)), _) => annotation.end,
        // The `?` belongs to the name too
        (None, AstKind::FormalParameter(parameter)) if parameter.optional => {
            if parameter.initializer.is_some() {
                // `a? = 1` does not compile, and the default is no part of the name
                let rest = ctx.source_range(Span::new(span.end, parameter.span.end));
                rest.find('?')
                    .and_then(|at| u32::try_from(at + 1).ok())
                    .map_or(span.end, |length| span.end + length)
            } else {
                parameter.span.end
            }
        }
        _ => span.end,
    };
    Span::new(span.start, end)
}
