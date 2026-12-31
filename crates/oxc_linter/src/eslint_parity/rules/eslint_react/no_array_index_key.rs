use oxc_ast::{
    AstKind,
    ast::{CallExpression, Expression, JSXAttributeValue, ObjectPropertyKind, PropertyKey},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        eslint_react::{
            argument_kind, callee_name, climb_type_expressions, expression_kind, find_variable,
            identifier_name, is_api, is_api_call, is_plain_attribute, is_same_node,
            jsx_expression_kind, params, unwrap, unwrap_expression,
        },
        scope_manager::DefinitionKind,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoArrayIndexKey;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows the index of an array item as its `key`.
    ///
    /// ### Why is this bad?
    ///
    /// React uses the key to match items between renders. If the list changes its order, the index
    /// stays the same while the item behind it is another one, so state and DOM nodes end up at the
    /// wrong item. Use an ID from the data.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function List({ items }) {
    ///   return items.map((item, index) => <li key={index}>{item.name}</li>);
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function List({ items }) {
    ///   return items.map((item) => <li key={item.id}>{item.name}</li>);
    /// }
    /// ```
    NoArrayIndexKey,
    eslint_react,
    suspicious,
    alias = "x-no-array-index-key",
    version = "1.100.0",
    short_description = "Disallow array indexes as keys.",
);

impl Rule for NoArrayIndexKey {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let mut found = Vec::new();
        match node.kind() {
            AstKind::JSXAttribute(attribute) => {
                if is_plain_attribute(attribute, "key")
                    && let Some(JSXAttributeValue::ExpressionContainer(container)) =
                        &attribute.value
                    && let Some(value) = jsx_expression_kind(&container.expression)
                {
                    find_indexes(value, &mut found, ctx);
                }
            }
            AstKind::CallExpression(call) => {
                for property in keys_in_props(call, ctx) {
                    find_indexes(property, &mut found, ctx);
                }
            }
            _ => return,
        }
        for span in found {
            ctx.diagnostic(
                OxcDiagnostic::warn("Do not use item index in the array as its key.")
                    .with_label(span),
            );
        }
    }
}

/// Values of `key` in the props of `createElement(type, { key })` and `cloneElement(child, { key })`.
fn keys_in_props<'a>(
    call: &'a CallExpression<'a>,
    ctx: &LintContext<'a>,
) -> impl Iterator<Item = AstKind<'a>> {
    let node = AstKind::CallExpression(call);
    let props = call.arguments.get(1).map(argument_kind);
    let props = if is_api_call(node, "createElement", ctx) {
        props.map(unwrap)
    } else {
        // The original looks through a type assertion for `createElement` only
        props.filter(|_| is_api_call(node, "cloneElement", ctx))
    };
    let properties = match props {
        Some(AstKind::ObjectExpression(it)) => it.properties.as_slice(),
        _ => &[],
    };
    properties.iter().filter_map(|property| {
        let ObjectPropertyKind::ObjectProperty(property) = property else { return None };
        let is_key = match &property.key {
            PropertyKey::StaticIdentifier(it) => it.name == "key",
            PropertyKey::StaticStringLiteral(it) => it.value == "key",
            _ => false,
        };
        is_key.then(|| expression_kind(&property.value))
    })
}

/// Collects the array indexes that a key is made of.
fn find_indexes<'a>(node: AstKind<'a>, found: &mut Vec<Span>, ctx: &LintContext<'a>) {
    let index_span = |expression: &'a Expression<'a>| match expression_kind(expression) {
        node @ AstKind::IdentifierReference(it) if is_array_index(node, ctx) => Some(it.span),
        _ => None,
    };
    match node {
        AstKind::IdentifierReference(it) => {
            if is_array_index(node, ctx) {
                found.push(it.span);
            }
        }
        // `foo-${index}`, but not `foo-${item.type + index}`
        AstKind::TemplateLiteral(it) => found.extend(it.expressions.iter().filter_map(index_span)),
        AstKind::BinaryExpression(it) => {
            for side in [&it.left, &it.right] {
                find_indexes_in_operand(expression_kind(side), found, ctx);
            }
        }
        AstKind::PrivateInExpression(it) => {
            find_indexes_in_operand(expression_kind(&it.right), found, ctx);
        }
        AstKind::ConditionalExpression(it) => {
            find_indexes(expression_kind(&it.consequent), found, ctx);
            find_indexes(expression_kind(&it.alternate), found, ctx);
        }
        AstKind::LogicalExpression(it) => {
            find_indexes(expression_kind(&it.left), found, ctx);
            find_indexes(expression_kind(&it.right), found, ctx);
        }
        AstKind::CallExpression(call) => match unwrap_expression(&call.callee) {
            // `index.toString()`
            AstKind::StaticMemberExpression(callee)
                if callee_name(&call.callee) == Some("toString") =>
            {
                found.extend(index_span(&callee.object));
            }
            // `String(index)`
            AstKind::IdentifierReference(callee)
                if matches!(callee.name.as_str(), "Number" | "String") =>
            {
                if let Some(argument) = call.arguments.first()
                    && let AstKind::IdentifierReference(it) = argument_kind(argument)
                    && is_array_index(AstKind::IdentifierReference(it), ctx)
                {
                    found.push(it.span);
                }
            }
            _ => {}
        },
        _ => {}
    }
}

/// Looks into one side of a binary expression. Only names and more binary expressions count there.
///
/// `find_indexes` calls it. ESTree has a binary expression for `#name in value` too.
fn find_indexes_in_operand<'a>(node: AstKind<'a>, found: &mut Vec<Span>, ctx: &LintContext<'a>) {
    if matches!(
        node,
        AstKind::IdentifierReference(_)
            | AstKind::BinaryExpression(_)
            | AstKind::PrivateInExpression(_)
    ) {
        find_indexes(node, found, ctx);
    }
}

/// Position of the index in the parameters of an array method's callback.
fn index_position(method: &str) -> Option<usize> {
    match method {
        "every" | "filter" | "find" | "findIndex" | "findLast" | "findLastIndex" | "flatMap"
        | "forEach" | "map" | "some" => Some(1),
        "reduce" | "reduceRight" => Some(2),
        _ => None,
    }
}

/// Whether an identifier is the index parameter of an array method's callback.
///
/// Same as `isArrayIndexReference`.
fn is_array_index<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
    let scopes = ctx.scope_manager();
    let definition = identifier_name(node)
        .and_then(|name| scopes.variables[find_variable(name, node, ctx)?].defs.first());
    let Some(definition) = definition.filter(|it| it.kind == DefinitionKind::Parameter) else {
        return false;
    };
    let callback = ctx.nodes().kind(definition.node);
    let is_callback = match callback {
        AstKind::Function(it) => it.is_expression(),
        AstKind::ArrowFunctionExpression(_) => true,
        _ => false,
    };
    if !is_callback {
        return false;
    }
    let (argument, call) = climb_type_expressions(callback, ctx);
    let AstKind::CallExpression(call) = call else { return false };
    let callee = unwrap_expression(&call.callee);
    let method = match callee {
        AstKind::StaticMemberExpression(it) => it.property.name.as_str(),
        // The original also accepts the variable in `items[map]`
        AstKind::ComputedMemberExpression(it) => match expression_kind(&it.expression) {
            AstKind::IdentifierReference(it) => it.name.as_str(),
            _ => return false,
        },
        _ => return false,
    };
    let Some(index_position) = index_position(method) else { return false };
    // `Children.map(children, callback)`
    let is_children_api =
        is_api(callee, "Children.map", ctx) || is_api(callee, "Children.forEach", ctx);
    let callback_position = usize::from(is_children_api);
    if !call
        .arguments
        .get(callback_position)
        .is_some_and(|it| is_same_node(argument_kind(it), argument))
    {
        return false;
    }
    params(callback)
        .nth(index_position)
        .and_then(|param| param.pattern()?.get_binding_identifier())
        .is_some_and(|name| name.span.start == definition.name.start)
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoArrayIndexKey>();
}
