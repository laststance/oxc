use std::borrow::Cow;

use rustc_hash::{FxHashMap, FxHashSet};

use oxc_ast::{
    AstKind,
    ast::{Expression, JSXAttribute, JSXAttributeName, JSXAttributeValue},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        js_text::{js_text, jsx_attribute_text},
        laststance_react_next::{estree_parent, static_callee},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoDuplicateKey;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows the same `key` on two siblings of a list.
    ///
    /// ### Why is this bad?
    ///
    /// React tells siblings apart by their `key`. With the same one it mixes up their state.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// [<li key="a" />, <li key="a" />];
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// [<li key="a" />, <li key="b" />];
    /// ```
    NoDuplicateKey,
    laststance_react_next,
    correctness,
    version = "1.100.0",
    short_description = "Disallow duplicate `key` props on sibling elements.",
);

/// A `key` that JavaScript can compare, as the value of an ESTree `Literal`.
#[derive(PartialEq, Eq, Hash)]
enum Key<'a> {
    Text(Cow<'a, str>),
    Number(u64),
    Boolean(bool),
    BigInt(String),
    /// Every regular expression is an object of its own.
    RegExp(u32),
}

/// The keys under one parent, or under one `map` call.
#[derive(Default)]
struct Siblings<'a, 'b> {
    keys: Vec<(&'b JSXAttribute<'a>, Option<Key<'a>>)>,
    /// A fixed key in a `map` callback is the same for every item.
    repeats: bool,
}

impl Rule for NoDuplicateKey {
    fn run_once(&self, ctx: &LintContext) {
        // The original skips files without `key=`, so `key = "a"` alone goes unchecked
        if !ctx.source_text().contains("key=") {
            return;
        }
        let mut roots: Vec<Siblings> = Vec::new();
        let mut root_of: FxHashMap<NodeId, usize> = FxHashMap::default();
        for node in ctx.nodes() {
            let AstKind::JSXAttribute(attribute) = node.kind() else { continue };
            if !matches!(&attribute.name, JSXAttributeName::Identifier(name) if name.name == "key")
            {
                continue;
            }
            let element = ctx.nodes().parent_id(ctx.nodes().parent_id(node.id()));
            let (parent, _) = estree_parent(element, ctx);
            let value = static_key(attribute, ctx);
            let (root, repeats) = if matches!(
                ctx.nodes().kind(parent),
                AstKind::ArrayExpression(_) | AstKind::JSXElement(_) | AstKind::JSXFragment(_)
            ) {
                (parent, false)
            } else if let Some(map) = enclosing_map_call(element, ctx) {
                (map, value.is_some())
            } else {
                continue;
            };
            let index = *root_of.entry(root).or_insert_with(|| {
                roots.push(Siblings::default());
                roots.len() - 1
            });
            roots[index].keys.push((attribute, value));
            roots[index].repeats |= repeats;
        }
        for siblings in roots {
            let mut used = FxHashSet::default();
            let twice: FxHashSet<&Key> = siblings
                .keys
                .iter()
                .filter_map(|(_, value)| value.as_ref())
                .filter(|value| !used.insert(*value))
                .collect();
            for (attribute, value) in &siblings.keys {
                if siblings.repeats || value.as_ref().is_some_and(|value| twice.contains(value)) {
                    ctx.diagnostic(
                        OxcDiagnostic::warn(
                            "The 'key' prop must be unique to its sibling elements.",
                        )
                        .with_label(attribute.span),
                    );
                }
            }
        }
    }
}

/// `getStaticKeyValue`: the literal that a `key` is written with. `null` counts as none.
fn static_key<'a>(attribute: &JSXAttribute<'a>, ctx: &LintContext<'a>) -> Option<Key<'a>> {
    match attribute.value.as_ref()? {
        JSXAttributeValue::StringLiteral(literal) => {
            Some(Key::Text(jsx_attribute_text(literal, ctx)))
        }
        JSXAttributeValue::ExpressionContainer(container) => {
            match container.expression.as_expression()?.without_parentheses() {
                Expression::StringLiteral(literal) => Some(Key::Text(js_text(literal.value))),
                Expression::NumericLiteral(literal) => Some(Key::Number(literal.value.to_bits())),
                Expression::BooleanLiteral(literal) => Some(Key::Boolean(literal.value)),
                Expression::BigIntLiteral(literal) => Some(Key::BigInt(literal.value.to_string())),
                Expression::RegExpLiteral(literal) => Some(Key::RegExp(literal.span.start)),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The nearest `map` call around an element, if the element belongs to its callback directly.
fn enclosing_map_call(element: NodeId, ctx: &LintContext<'_>) -> Option<NodeId> {
    let nodes = ctx.nodes();
    let map = nodes.ancestors(element).find(|ancestor| {
        matches!(ancestor.kind(), AstKind::CallExpression(call)
            if static_callee(&call.callee).is_some_and(|member| member.property.name == "map"))
    })?;
    let AstKind::CallExpression(call) = map.kind() else { return None };
    let callback = call.arguments.first()?.as_expression()?.without_parentheses();
    let callback = match callback {
        Expression::ArrowFunctionExpression(arrow) => arrow.node_id.get(),
        Expression::FunctionExpression(function) => function.node_id.get(),
        _ => return None,
    };
    let function = nodes.ancestors(element).find(|ancestor| {
        matches!(ancestor.kind(), AstKind::Function(_) | AstKind::ArrowFunctionExpression(_))
    })?;
    (function.id() == callback).then_some(map.id())
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoDuplicateKey>();
}
