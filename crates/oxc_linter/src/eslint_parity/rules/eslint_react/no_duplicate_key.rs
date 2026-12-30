use oxc_ast::{
    AstKind,
    ast::{ArrayExpressionElement, CallExpression, Expression, JSXAttribute, JSXAttributeValue},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_syntax::node::NodeId;
use rustc_hash::FxHashMap;

use crate::{
    context::{ContextHost, LintContext},
    eslint_parity::utils::{
        eslint_react::{
            ancestors, argument_kind, expression_kind, identifier_name, is_api, is_api_call,
            is_function, is_plain_attribute, is_same_node, is_type_or_chain_expression,
            jsx_expression_kind, member_object, parent, unwrap, unwrap_expression,
        },
        js_text::jsx_attribute_text,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoDuplicateKey;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows the same `key` on sibling elements.
    ///
    /// ### Why is this bad?
    ///
    /// React uses the key to tell siblings apart. With two equal keys, it can drop one of the elements
    /// or show it twice.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// const list = [<li key="a">Apple</li>, <li key="a">Avocado</li>];
    ///
    /// const items = fruits.map((fruit) => <li key="fruit">{fruit}</li>);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// const list = [<li key="a">Apple</li>, <li key="b">Avocado</li>];
    ///
    /// const items = fruits.map((fruit) => <li key={fruit}>{fruit}</li>);
    /// ```
    NoDuplicateKey,
    eslint_react,
    correctness,
    alias = "x-no-duplicate-key",
    version = "1.100.0",
    short_description = "Disallow duplicate keys on sibling elements.",
);

impl Rule for NoDuplicateKey {
    fn run_once(&self, ctx: &LintContext) {
        // Keys that were seen so far, by the array, element or fragment that holds their elements
        let mut siblings: FxHashMap<NodeId, Vec<(&JSXAttribute<'_>, bool)>> = FxHashMap::default();
        for node in ctx.nodes().iter() {
            let AstKind::JSXAttribute(key) = node.kind() else { continue };
            if !is_plain_attribute(key, "key") {
                continue;
            }
            let element = parent(parent(node.kind(), ctx), ctx);
            let container = parent(element, ctx);
            if matches!(
                container,
                AstKind::ArrayExpression(_) | AstKind::JSXElement(_) | AstKind::JSXFragment(_)
            ) {
                if is_rekeyed_by_children_call(container, ctx) {
                    continue;
                }
                let keys = siblings.entry(container.node_id()).or_default();
                let mut is_duplicate = false;
                for (other, is_other_duplicate) in keys.iter_mut() {
                    if has_same_value(other, key, ctx) {
                        *is_other_duplicate = true;
                        is_duplicate = true;
                    }
                }
                keys.push((key, is_duplicate));
            } else if is_static_key(key) && is_repeated_by_map(element, ctx) {
                report(key, ctx);
            }
        }
        let mut duplicates: Vec<_> = siblings
            .into_values()
            .flatten()
            .filter_map(|(key, is_duplicate)| is_duplicate.then_some(key))
            .collect();
        duplicates.sort_unstable_by_key(|key| key.span.start);
        for key in duplicates {
            report(key, ctx);
        }
    }

    fn should_run(&self, ctx: &ContextHost) -> bool {
        ctx.source_text().contains("key")
    }
}

fn report(key: &JSXAttribute<'_>, ctx: &LintContext<'_>) {
    ctx.diagnostic(
        OxcDiagnostic::warn("The 'key' prop must be unique to its sibling elements.")
            .with_label(key.span),
    );
}

/// Whether two keys have the same text.
///
/// The original never finds `key={1}` equal to `key={1}`, because it does not look into the braces.
fn has_same_value<'a>(a: &JSXAttribute<'a>, b: &JSXAttribute<'a>, ctx: &LintContext<'a>) -> bool {
    matches!((&a.value, &b.value),
        (Some(JSXAttributeValue::StringLiteral(a)), Some(JSXAttributeValue::StringLiteral(b)))
            if jsx_attribute_text(a, ctx) == jsx_attribute_text(b, ctx))
}

/// Whether a key is the same for every item of a list.
fn is_static_key(key: &JSXAttribute<'_>) -> bool {
    match &key.value {
        // `key` alone means `key={true}`
        None | Some(JSXAttributeValue::StringLiteral(_)) => true,
        Some(JSXAttributeValue::ExpressionContainer(container)) => {
            match jsx_expression_kind(&container.expression).map(unwrap) {
                None | Some(AstKind::NullLiteral(_)) => false,
                Some(AstKind::TemplateLiteral(it)) => it.expressions.is_empty(),
                Some(value) => value.is_literal(),
            }
        }
        _ => false,
    }
}

/// Whether `Children.toArray` or `Children.map` gives new keys to the elements in `container`.
fn is_rekeyed_by_children_call<'a>(container: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
    if matches!(container, AstKind::JSXElement(_)) {
        return false;
    }
    for kind in ancestors(container, ctx) {
        if is_api_call(kind, "Children.toArray", ctx) || is_api_call(kind, "Children.map", ctx) {
            return true;
        }
        // Both functions look into nested lists
        let is_flattened = matches!(
            kind,
            AstKind::ArrayExpression(_)
                | AstKind::ConditionalExpression(_)
                | AstKind::JSXExpressionContainer(_)
                | AstKind::JSXFragment(_)
                | AstKind::LogicalExpression(_)
                | AstKind::SpreadElement(_)
        ) || is_type_or_chain_expression(kind);
        if !is_flattened {
            return false;
        }
    }
    false
}

/// Whether the callback of a `.map()` call returns an element for each item of a list.
fn is_repeated_by_map<'a>(element: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
    let Some(AstKind::CallExpression(call)) = ancestors(element, ctx)
        .find(|kind| matches!(kind, AstKind::CallExpression(call) if is_map_method(&call.callee)))
    else {
        return false;
    };
    let callee = AstKind::from_expression(&call.callee);
    if is_api(callee, "Children.map", ctx) || is_api(callee, "Children.toArray", ctx) {
        return false;
    }
    let Some(callback) = call.arguments.first().map(|it| unwrap(argument_kind(it))) else {
        return false;
    };
    is_function(callback)
        && is_returned_by(element, callback, ctx)
        && !maps_at_most_one_element(call)
}

fn is_map_method<'a>(callee: &'a Expression<'a>) -> bool {
    match unwrap_expression(callee) {
        AstKind::StaticMemberExpression(it) => it.property.name == "map",
        // The original also accepts the variable in `items[map]`
        AstKind::ComputedMemberExpression(it) => {
            identifier_name(expression_kind(&it.expression)) == Some("map")
        }
        _ => false,
    }
}

/// Whether a function returns an element itself, not as a part of something else.
fn is_returned_by<'a>(element: AstKind<'a>, function: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
    let mut node = element;
    let mut is_in_return = false;
    for above in ancestors(element, ctx) {
        let continues = match above {
            _ if is_same_node(above, function) => {
                return is_in_return
                    || matches!(above, AstKind::ArrowFunctionExpression(it)
                        if it.body.as_expression().is_some_and(|body| is_same_node(expression_kind(body), node)));
            }
            _ if is_type_or_chain_expression(above) => true,
            AstKind::LogicalExpression(_) => true,
            AstKind::ConditionalExpression(it) => !is_same_node(expression_kind(&it.test), node),
            AstKind::SequenceExpression(it) => {
                it.expressions.last().is_some_and(|last| is_same_node(expression_kind(last), node))
            }
            AstKind::ReturnStatement(_) => {
                is_in_return = true;
                true
            }
            AstKind::BlockStatement(_) | AstKind::FunctionBody(_) | AstKind::IfStatement(_) => {
                is_in_return
            }
            _ => false,
        };
        if !continues {
            return false;
        }
        node = above;
    }
    false
}

/// Whether a list has at most one item, such as `[item].map(...)`.
fn maps_at_most_one_element(call: &CallExpression<'_>) -> bool {
    member_object(unwrap_expression(&call.callee)).is_some_and(|object| {
        matches!(unwrap_expression(object), AstKind::ArrayExpression(it)
            if it.elements.len() <= 1 && !it.elements.iter().any(ArrayExpressionElement::is_spread))
    })
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoDuplicateKey>();
}
