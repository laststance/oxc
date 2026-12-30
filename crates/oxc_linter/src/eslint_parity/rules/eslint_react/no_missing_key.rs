use oxc_ast::{
    AstKind,
    ast::{
        ArrowFunctionExpression, CallExpression, Class, Expression, Function, JSXAttributeItem,
        JSXAttributeName, ReturnStatement,
    },
};
use oxc_ast_visit::Visit;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;
use oxc_syntax::scope::ScopeFlags;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::eslint_react::{
        ancestors, argument_kind, expression_kind, function_body, identifier_name, is_api_call,
        is_function, unwrap, unwrap_expression,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoMissingKey;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a `key` for elements in a list.
    ///
    /// ### Why is this bad?
    ///
    /// React uses the key to match the items of a list between renders. Without one it goes by
    /// position, so state and DOM nodes end up at the wrong item when the list changes.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function List({ items }) {
    ///   return items.map((item) => <li>{item.name}</li>);
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function List({ items }) {
    ///   return items.map((item) => <li key={item.id}>{item.name}</li>);
    /// }
    /// ```
    NoMissingKey,
    eslint_react,
    correctness,
    alias = "x-no-missing-key",
    version = "1.100.0",
    short_description = "Require a `key` for elements in a list.",
);

impl Rule for NoMissingKey {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let mut found = Vec::new();
        match node.kind() {
            AstKind::ArrayExpression(array) => {
                for element in array.elements.iter().filter_map(|element| element.as_expression()) {
                    find_elements_without_key(expression_kind(element), &mut found);
                }
            }
            AstKind::CallExpression(call) => {
                for value in callback_results(call) {
                    find_elements_without_key(expression_kind(value), &mut found);
                }
            }
            _ => return,
        }
        // `Children.toArray` gives every element a key. The search is slow, so it comes last.
        let is_in_to_array = |kind| is_api_call(kind, "Children.toArray", ctx);
        if found.is_empty()
            || is_in_to_array(node.kind())
            || ancestors(node.kind(), ctx).any(is_in_to_array)
        {
            return;
        }
        for (span, message) in found {
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
        }
    }
}

const MISSING_KEY: &str = "Missing 'key' for element when rendering list.";
const FRAGMENT_SYNTAX: &str =
    "Use fragment component instead of '<>' because it does not support `key`.";

/// What the callback of `map`, `flatMap` or `Array.from` returns.
fn callback_results<'a>(call: &'a CallExpression<'a>) -> Vec<&'a Expression<'a>> {
    let method = match unwrap_expression(&call.callee) {
        AstKind::StaticMemberExpression(it) => it.property.name.as_str(),
        // The original also accepts the variable in `items[map]`
        AstKind::ComputedMemberExpression(it) => {
            identifier_name(expression_kind(&it.expression)).unwrap_or_default()
        }
        _ => return vec![],
    };
    let position = match method {
        "map" | "flatMap" => 0,
        "from" => 1,
        _ => return vec![],
    };
    let Some(callback) = call.arguments.get(position).map(|it| unwrap(argument_kind(it))) else {
        return vec![];
    };
    if let AstKind::ArrowFunctionExpression(it) = callback
        && let Some(body) = it.body.as_expression()
    {
        return vec![body];
    }
    let mut returns = Returns::default();
    if is_function(callback)
        && let Some(body) = function_body(callback)
    {
        returns.visit_function_body(body);
    }
    returns.0
}

/// Collects the returned expressions of one function, without those of functions inside it.
#[derive(Default)]
struct Returns<'a>(Vec<&'a Expression<'a>>);

impl<'a> Visit<'a> for Returns<'a> {
    fn visit_return_statement(&mut self, statement: &ReturnStatement<'a>) {
        if let Some(argument) = &statement.argument {
            self.0.push(self.alloc(argument));
        }
    }

    fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}

    fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}

    fn visit_class(&mut self, _: &Class<'a>) {}
}

fn find_elements_without_key(node: AstKind<'_>, found: &mut Vec<(Span, &'static str)>) {
    match unwrap(node) {
        AstKind::JSXElement(element) => {
            let can_have_key =
                element.opening_element.attributes.iter().any(|attribute| match attribute {
                    JSXAttributeItem::Attribute(it) => {
                        matches!(&it.name, JSXAttributeName::Identifier(name) if name.name == "key")
                    }
                    // `{...props}` can hold a key
                    JSXAttributeItem::SpreadAttribute(_) => true,
                });
            if !can_have_key {
                found.push((element.span, MISSING_KEY));
            }
        }
        AstKind::JSXFragment(fragment) => found.push((fragment.span, FRAGMENT_SYNTAX)),
        AstKind::ConditionalExpression(it) => {
            find_elements_without_key(expression_kind(&it.consequent), found);
            find_elements_without_key(expression_kind(&it.alternate), found);
        }
        AstKind::LogicalExpression(it) => {
            find_elements_without_key(expression_kind(&it.left), found);
            find_elements_without_key(expression_kind(&it.right), found);
        }
        _ => {}
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoMissingKey>();
}
