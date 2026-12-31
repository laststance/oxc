//! Access to members, for rules that look at what a file takes from an imported module.

use oxc_ast::{
    AstKind,
    ast::{Expression, JSXElementName, JSXMemberExpressionObject, TSTypeName},
};
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{AstNode, context::LintContext};

/// `object.property`, as the `MemberExpression` of ESTree.
#[derive(Debug, Clone, Copy)]
pub struct Member<'a> {
    pub node: NodeId,
    pub span: Span,
    /// Name and node of the object, if that is an identifier.
    pub object: Option<(&'a str, NodeId)>,
    /// Name of the property, also in `object[property]`.
    pub property: Option<&'a str>,
    pub property_span: Span,
    pub is_computed: bool,
    /// `implements a.b` and `interface C extends a.b`.
    pub is_type: bool,
}

impl<'a> Member<'a> {
    pub fn new(node: &AstNode<'a>, ctx: &LintContext<'a>) -> Option<Self> {
        let identifier = |expression: &'a Expression<'a>| match expression.without_parentheses() {
            Expression::Identifier(name) => Some((name.name.as_str(), name.node_id())),
            _ => None,
        };
        let member = Self {
            node: node.id(),
            span: node.span(),
            object: None,
            property: None,
            property_span: node.span(),
            is_computed: false,
            is_type: false,
        };
        Some(match node.kind() {
            AstKind::StaticMemberExpression(expression) => Self {
                object: identifier(&expression.object),
                property: Some(expression.property.name.as_str()),
                property_span: expression.property.span,
                is_type: is_in_heritage(node, ctx),
                ..member
            },
            AstKind::PrivateFieldExpression(expression) => Self {
                object: identifier(&expression.object),
                property: Some(expression.field.name.as_str()),
                property_span: expression.field.span,
                ..member
            },
            AstKind::ComputedMemberExpression(expression) => Self {
                object: identifier(&expression.object),
                property: identifier(&expression.expression).map(|(name, _)| name),
                property_span: expression.expression.without_parentheses().span(),
                is_computed: true,
                ..member
            },
            // The class in `class A implements b.c` has an expression there in ESTree
            AstKind::TSQualifiedName(name) if is_in_heritage(node, ctx) => Self {
                object: match &name.left {
                    TSTypeName::IdentifierReference(left) => {
                        Some((left.name.as_str(), left.node_id()))
                    }
                    _ => None,
                },
                property: Some(name.right.name.as_str()),
                property_span: name.right.span,
                is_type: true,
                ..member
            },
            _ => return None,
        })
    }

    /// The member expression right around this one.
    pub fn parent(&self, ctx: &LintContext<'a>) -> Option<Self> {
        Self::new(parent_of(self.node, ctx), ctx)
    }
}

/// The parent in ESTree, which has no parentheses.
pub fn parent_of<'c, 'a>(node: NodeId, ctx: &'c LintContext<'a>) -> &'c AstNode<'a> {
    let nodes = ctx.nodes();
    nodes
        .ancestors(node)
        .find(|parent| !matches!(parent.kind(), AstKind::ParenthesizedExpression(_)))
        .unwrap_or_else(|| nodes.get_node(node))
}

/// Whether a chain of names stands behind `implements`, or behind `extends` of an interface.
fn is_in_heritage(node: &AstNode, ctx: &LintContext) -> bool {
    let mut current = node.span();
    for parent in ctx.nodes().ancestors(node.id()) {
        match parent.kind() {
            AstKind::TSQualifiedName(name) if name.left.span() == current => {}
            AstKind::StaticMemberExpression(member) if member.object.span() == current => {}
            AstKind::TSClassImplements(_) | AstKind::TSInterfaceHeritage(_) => return true,
            _ => return false,
        }
        current = parent.span();
    }
    false
}

/// `<Object.Property />`, with its object if that is a plain name.
#[derive(Debug, Clone, Copy)]
pub struct TagMember<'a> {
    pub node: NodeId,
    pub object: Option<(&'a str, NodeId)>,
    pub property: &'a str,
    pub property_span: Span,
}

impl<'a> TagMember<'a> {
    pub fn new(node: &AstNode<'a>) -> Option<Self> {
        let AstKind::JSXMemberExpression(member) = node.kind() else { return None };
        let object = match &member.object {
            JSXMemberExpressionObject::IdentifierReference(name) => {
                Some((name.name.as_str(), name.node_id()))
            }
            _ => None,
        };
        Some(Self {
            node: node.id(),
            object,
            property: member.property.name.as_str(),
            property_span: member.property.span,
        })
    }

    pub fn parent(&self, ctx: &LintContext<'a>) -> Option<Self> {
        Self::new(ctx.nodes().parent_node(self.node))
    }
}

/// Whether a name is a part of `</Foo.Bar>`, which says the same as the opening tag.
pub fn is_in_closing_tag(node: NodeId, ctx: &LintContext) -> bool {
    let nodes = ctx.nodes();
    let parent = nodes
        .ancestor_kinds(node)
        .find(|parent| !matches!(parent, AstKind::JSXMemberExpression(_)));
    matches!(parent, Some(AstKind::JSXClosingElement(_)))
}

/// Whether a name is the whole name of an opening tag, and not a part of one.
pub fn is_opening_tag(node: NodeId, ctx: &LintContext) -> bool {
    matches!(ctx.nodes().parent_kind(node), AstKind::JSXOpeningElement(element)
        if matches!(&element.name, JSXElementName::IdentifierReference(_)))
}
