//! `compareNodes.ts`, whether an expression starts with another one.

use std::{cell::OnceCell, cell::RefCell, mem};

use rustc_hash::FxHashMap;

use oxc_ast::{
    AstKind,
    ast::{ChainElement, Expression},
};
use oxc_span::GetSpan;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        estree_tree::{EstreeId, EstreeTree, Value},
        typescript::unparenthesized,
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Comparison {
    Equal,
    /// The second expression reads something from the first one, as `a.b` does from `a`.
    Subset,
    Invalid,
}

impl Comparison {
    fn equal_if(is_equal: bool) -> Self {
        if is_equal { Self::Equal } else { Self::Invalid }
    }

    fn subset_if(self) -> Self {
        if self == Self::Invalid { Self::Invalid } else { Self::Subset }
    }
}

pub struct NodeComparer<'c, 'a> {
    ctx: &'c LintContext<'a>,
    /// Most comparisons work without it, and it takes a walk through the whole file.
    tree: OnceCell<EstreeTree>,
    known: RefCell<FxHashMap<(EstreeId, EstreeId), Comparison>>,
}

impl<'c, 'a> NodeComparer<'c, 'a> {
    pub fn new(ctx: &'c LintContext<'a>) -> Self {
        Self { ctx, tree: OnceCell::new(), known: RefCell::default() }
    }

    /// Compares two expressions that are not the object or callee of another one.
    pub fn compare(&self, a: AstKind<'a>, b: AstKind<'a>) -> Comparison {
        let (a, b) = (without_chain(a), without_chain(b));
        if is_static_path(a) {
            return compare_with_path(a, b);
        }
        if !has_same_root(a, b) {
            return Comparison::Invalid;
        }
        let tree = self.tree.get_or_init(|| EstreeTree::new(self.ctx.nodes().program()));
        let id_of = |node: AstKind<'a>| {
            let mut id = tree.find_outermost(node.span())?;
            // These have the range of the expression inside of them
            while matches!(tree.r#type(id), "ExpressionStatement" | "ChainExpression") {
                id = tree.node(id, "expression")?;
            }
            Some(id)
        };
        match (id_of(a), id_of(b)) {
            (Some(a), Some(b)) => self.compare_nodes(tree, a, b),
            _ => Comparison::Invalid,
        }
    }

    fn compare_nodes(&self, tree: &EstreeTree, a: EstreeId, b: EstreeId) -> Comparison {
        if let Some(known) = self.known.borrow().get(&(a, b)) {
            return *known;
        }
        let result = if tree.r#type(a) == tree.r#type(b) {
            self.compare_same_type(tree, a, b)
        } else {
            self.compare_other_type(tree, a, b)
        };
        self.known.borrow_mut().insert((a, b), result);
        result
    }

    fn compare_other_type(&self, tree: &EstreeTree, a: EstreeId, b: EstreeId) -> Comparison {
        let inner = |node: EstreeId| tree.node(node, "expression");
        // In `(a?.b).c` the parentheses end the chain, so such a chain is something else
        let is_open_chain = |node: EstreeId| {
            tree.r#type(node) == "ChainExpression"
                && !tree.parent(node).is_some_and(|parent| {
                    let field = match tree.r#type(parent) {
                        "MemberExpression" => "object",
                        "CallExpression" => "callee",
                        _ => return false,
                    };
                    tree.node(parent, field) == Some(node)
                })
        };
        for is_wrapper in [&is_open_chain as &dyn Fn(EstreeId) -> bool, &|node| {
            tree.r#type(node) == "TSNonNullExpression"
        }] {
            if is_wrapper(a) {
                return inner(a).map_or(Comparison::Invalid, |a| self.compare_nodes(tree, a, b));
            }
            if is_wrapper(b) {
                return inner(b).map_or(Comparison::Invalid, |b| self.compare_nodes(tree, a, b));
            }
        }
        if !matches!(
            tree.r#type(a),
            "CallExpression" | "Identifier" | "MemberExpression" | "MetaProperty"
        ) {
            return Comparison::Invalid;
        }
        let rest = match tree.r#type(b) {
            "MemberExpression" if !has_private_property(tree, b) => tree.node(b, "object"),
            "CallExpression" => tree.node(b, "callee"),
            _ => None,
        };
        rest.map_or(Comparison::Invalid, |rest| self.compare_nodes(tree, a, rest).subset_if())
    }

    fn compare_same_type(&self, tree: &EstreeTree, a: EstreeId, b: EstreeId) -> Comparison {
        let is_same_text = |name: &str| {
            let text = |node: EstreeId| tree.field(node, name).map(|value| tree.json(value));
            text(a) == text(b)
        };
        let is_equal = |name: &str| self.compare_fields(tree, a, b, name);
        match tree.r#type(a) {
            // Each of these gives a new value or changes one
            "ArrayExpression"
            | "ArrowFunctionExpression"
            | "ClassExpression"
            | "FunctionExpression"
            | "JSXElement"
            | "JSXFragment"
            | "NewExpression"
            | "ObjectExpression"
            | "AssignmentExpression"
            | "UpdateExpression"
            | "YieldExpression" => Comparison::Invalid,
            "CallExpression" => {
                let subset = tree
                    .node(b, "callee")
                    .map_or(Comparison::Invalid, |callee| self.compare_nodes(tree, a, callee));
                if subset != Comparison::Invalid {
                    return Comparison::Subset;
                }
                Comparison::equal_if(
                    is_equal("callee") && is_equal("arguments") && is_equal("typeArguments"),
                )
            }
            "ChainExpression" => tree
                .node(b, "expression")
                .map_or(Comparison::Invalid, |b| self.compare_nodes(tree, a, b)),
            "Identifier" | "PrivateIdentifier" => Comparison::equal_if(is_same_text("name")),
            // Two regular expressions are never the same object
            "Literal" => {
                Comparison::equal_if(is_same_text("raw") && tree.field(a, "regex").is_none())
            }
            "MemberExpression" => {
                if has_private_property(tree, b) {
                    return Comparison::Invalid;
                }
                let subset = tree
                    .node(b, "object")
                    .map_or(Comparison::Invalid, |object| self.compare_nodes(tree, a, object));
                if subset != Comparison::Invalid {
                    return Comparison::Subset;
                }
                if tree.is_true(a, "computed") != tree.is_true(b, "computed") || !is_equal("object")
                {
                    return Comparison::Invalid;
                }
                // The original passes this answer on, whatever it is
                match (tree.node(a, "property"), tree.node(b, "property")) {
                    (Some(a), Some(b)) => self.compare_nodes(tree, a, b),
                    _ => Comparison::Invalid,
                }
            }
            // The original leaves out what stands between the texts
            "TSTemplateLiteralType" | "TemplateLiteral" => Comparison::equal_if(is_equal("quasis")),
            "TemplateElement" => {
                let text = |node: EstreeId| {
                    let value = tree.node(node, "value")?;
                    tree.field(value, "cooked").map(|cooked| tree.json(cooked))
                };
                Comparison::equal_if(text(a) == text(b))
            }
            _ => Comparison::equal_if(
                tree.fields(a).iter().all(|(name, _)| self.compare_fields(tree, a, b, name)),
            ),
        }
    }

    /// Whether a field has equal nodes. The original does not look at operators and flags.
    fn compare_fields(&self, tree: &EstreeTree, a: EstreeId, b: EstreeId, name: &str) -> bool {
        match (tree.field(a, name), tree.field(b, name)) {
            (Some(a), Some(b)) => self.compare_values(tree, a, b),
            (None, None) => true,
            _ => false,
        }
    }

    fn compare_values(&self, tree: &EstreeTree, a: Value, b: Value) -> bool {
        match (a, b) {
            (Value::Node(a), Value::Node(b)) => self.compare_nodes(tree, a, b) == Comparison::Equal,
            (Value::List(..), Value::List(..)) => {
                let (a, b) = (tree.items(a), tree.items(b));
                a.len() == b.len()
                    && a.iter().zip(b).all(|(a, b)| self.compare_values(tree, *a, *b))
            }
            (Value::Primitive(..), Value::Primitive(..)) => true,
            _ => false,
        }
    }
}

/// Private names cannot stand behind `?.` in TypeScript.
fn has_private_property(tree: &EstreeTree, member: EstreeId) -> bool {
    tree.node(member, "property").is_some_and(|it| tree.r#type(it) == "PrivateIdentifier")
}

fn without_chain(node: AstKind<'_>) -> AstKind<'_> {
    let AstKind::ChainExpression(it) = node else { return node };
    match &it.expression {
        ChainElement::CallExpression(it) => AstKind::CallExpression(it),
        ChainElement::TSNonNullExpression(it) => AstKind::TSNonNullExpression(it),
        ChainElement::ComputedMemberExpression(it) => AstKind::ComputedMemberExpression(it),
        ChainElement::StaticMemberExpression(it) => AstKind::StaticMemberExpression(it),
        ChainElement::PrivateFieldExpression(it) => AstKind::PrivateFieldExpression(it),
    }
}

/// What a member expression or call starts with.
fn object_of(node: AstKind<'_>) -> Option<&Expression<'_>> {
    Some(match node {
        AstKind::StaticMemberExpression(it) => &it.object,
        AstKind::ComputedMemberExpression(it) => &it.object,
        AstKind::PrivateFieldExpression(it) => &it.object,
        AstKind::CallExpression(it) => &it.callee,
        AstKind::TSNonNullExpression(it) => &it.expression,
        _ => return None,
    })
}

fn node_of<'a>(expression: &'a Expression<'a>) -> AstKind<'a> {
    AstKind::from_expression(unparenthesized(expression))
}

/// Whether the expression is a name or `this` with nothing but names behind it, as in `a.b.c`.
fn is_static_path(node: AstKind<'_>) -> bool {
    match node {
        AstKind::IdentifierReference(_) | AstKind::ThisExpression(_) => true,
        AstKind::StaticMemberExpression(it) => is_static_path(node_of(&it.object)),
        _ => false,
    }
}

/// Compares without the ESTree, for the most common kind of expression.
fn compare_with_path<'a>(path: AstKind<'a>, b: AstKind<'a>) -> Comparison {
    let compare_with_object = |object: &'a Expression<'a>| {
        // `this && this.a` is nothing that anybody writes
        if matches!(path, AstKind::ThisExpression(_)) {
            return Comparison::Invalid;
        }
        compare_with_path(path, node_of(object)).subset_if()
    };
    match b {
        // The chain in `(a?.b)!` ends there, but it still stands for `a?.b`
        AstKind::TSNonNullExpression(it) => {
            compare_with_path(path, without_chain(node_of(&it.expression)))
        }
        AstKind::CallExpression(it) => compare_with_object(&it.callee),
        AstKind::ComputedMemberExpression(it) => compare_with_object(&it.object),
        AstKind::StaticMemberExpression(it) => {
            let subset = compare_with_object(&it.object);
            if subset != Comparison::Invalid {
                return subset;
            }
            let AstKind::StaticMemberExpression(path) = path else { return Comparison::Invalid };
            Comparison::equal_if(
                path.property.name == it.property.name
                    && compare_with_path(node_of(&path.object), node_of(&it.object))
                        == Comparison::Equal,
            )
        }
        AstKind::IdentifierReference(it) => Comparison::equal_if(
            matches!(path, AstKind::IdentifierReference(path) if path.name == it.name),
        ),
        AstKind::ThisExpression(_) => {
            Comparison::equal_if(matches!(path, AstKind::ThisExpression(_)))
        }
        _ => Comparison::Invalid,
    }
}

/// Whether both expressions can start with the same value.
fn has_same_root<'a>(a: AstKind<'a>, b: AstKind<'a>) -> bool {
    let root_of = |node: AstKind<'a>| {
        let mut root = node;
        while let Some(object) = object_of(root) {
            root = without_chain(node_of(object));
        }
        root
    };
    match (root_of(a), root_of(b)) {
        (AstKind::IdentifierReference(a), AstKind::IdentifierReference(b)) => a.name == b.name,
        (a, b) => mem::discriminant(&a) == mem::discriminant(&b),
    }
}
