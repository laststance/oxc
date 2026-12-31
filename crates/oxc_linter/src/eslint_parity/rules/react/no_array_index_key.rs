use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        react::{Kind, Node, React, Step},
        react_presence::{imports_react, may_have_elements, may_name},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoArrayIndexKey;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows the index of an array as the `key` of an element.
    ///
    /// ### Why is this bad?
    ///
    /// React uses `key` to find out which items changed. An index says nothing about the item, so React can keep the state of the wrong component when the order changes.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// const list = things.map((thing, index) => <Hello key={index} />);
    /// const text = things.map((thing, index) => <Hello key={`thing-${index}`} />);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// const list = things.map((thing) => <Hello key={thing.id} />);
    /// ```
    NoArrayIndexKey,
    react,
    perf,
    version = "1.100.0",
    short_description = "Disallow the index of an array as `key`.",
);

impl Rule for NoArrayIndexKey {
    fn run_once(&self, ctx: &LintContext) {
        // What a file imports from `react` can be `cloneElement` under any name
        if !may_have_elements(ctx) && !may_name("cloneElement", ctx) && !imports_react(ctx) {
            return;
        }
        let react = ctx.react();
        let mut check = Check { index_names: vec![], ctx };
        for step in react.steps_of([Kind::JSXAttribute, Kind::CallExpression]) {
            match step {
                Step::Enter(node) if node.is(Kind::JSXAttribute) => check.check_attribute(node),
                Step::Enter(node) if node.is(Kind::CallExpression) => {
                    if is_create_or_clone(node, react) {
                        check.check_props(node);
                    } else {
                        check.index_names.extend(index_name(node, react));
                    }
                }
                Step::Exit(node)
                    if node.is(Kind::CallExpression) && index_name(node, react).is_some() =>
                {
                    check.index_names.pop();
                }
                _ => {}
            }
        }
    }
}

struct Check<'r, 'c, 'a> {
    /// Index parameters of the callbacks around the current node.
    index_names: Vec<&'c str>,
    ctx: &'r LintContext<'a>,
}

impl Check<'_, '_, '_> {
    /// Checks `key={index}`.
    fn check_attribute(&self, attribute: Node) {
        if attribute.get("name").and_then(Node::name) != Some("key") {
            return;
        }
        let container =
            attribute.get("value").filter(|value| value.is(Kind::JSXExpressionContainer));
        if let Some(expression) = container.and_then(|container| container.get("expression")) {
            self.check_key(expression);
        }
    }

    /// Checks `createElement("a", { key: index })`.
    fn check_props(&self, call: Node) {
        let props = call.nodes("arguments").nth(1);
        for property in props.iter().flat_map(|props| props.nodes("properties")) {
            if property.get("key").and_then(Node::name) == Some("key")
                && let Some(value) = property.get("value")
            {
                self.check_key(value);
            }
        }
    }

    fn is_index(&self, node: Node) -> bool {
        node.is(Kind::Identifier)
            && node.name().is_some_and(|name| self.index_names.contains(&name))
    }

    /// `checkPropValue`. It reports a text once for each index in it.
    fn check_key(&self, key: Node) {
        let (count, place) = match key.kind() {
            Kind::Identifier => (usize::from(self.is_index(key)), key),
            Kind::TemplateLiteral => {
                (key.nodes("expressions").filter(|part| self.is_index(*part)).count(), key)
            }
            Kind::BinaryExpression => (self.count_in_binary(key), key),
            Kind::CallExpression => match self.converted_index(key) {
                Some(place) => (1, place),
                None => return,
            },
            _ => return,
        };
        for _ in 0..count {
            self.ctx.diagnostic(
                OxcDiagnostic::warn("Do not use Array index in keys").with_label(place.span()),
            );
        }
    }

    /// How many operands of `"a" + index + "b"` are an index.
    fn count_in_binary(&self, node: Node) -> usize {
        if !node.is(Kind::BinaryExpression) {
            return usize::from(self.is_index(node));
        }
        ["left", "right"]
            .iter()
            .filter_map(|side| node.get(side))
            .map(|side| self.count_in_binary(side))
            .sum()
    }

    /// Where to report `index.toString()` and `String(index)`.
    fn converted_index<'n, 'b>(&self, call: Node<'n, 'b>) -> Option<Node<'n, 'b>> {
        let callee = call.get("callee")?;
        if callee.is(Kind::MemberExpression) {
            let is_to_string = callee.get("property").is_some_and(|property| {
                property.is(Kind::Identifier) && property.name() == Some("toString")
            });
            return (is_to_string && self.is_index(callee.get("object")?)).then_some(call);
        }
        let argument = call.nodes("arguments").next()?;
        (callee.name() == Some("String") && self.is_index(argument)).then_some(argument)
    }
}

/// Whether a call with props creates or clones an element. The original takes every function that
/// the file imports from `react` by name for one of these.
fn is_create_or_clone(call: Node, react: React) -> bool {
    let Some(callee) = call.get("callee").filter(|_| call.count("arguments") > 1) else {
        return false;
    };
    match callee.kind() {
        Kind::MemberExpression => {
            callee.object_name() == Some(react.pragma())
                && matches!(callee.property_name(), Some("createElement" | "cloneElement"))
        }
        Kind::Identifier => callee
            .name()
            .and_then(|name| react.variable_value(callee, name))
            .filter(|value| value.is(Kind::ImportSpecifier))
            .and_then(|specifier| specifier.parent()?.get("source"))
            .is_some_and(|source| source.value().as_str() == Some("react")),
        _ => false,
    }
}

/// `getMapIndexParamName`: the index parameter in the callback of `map` and the like.
fn index_name<'c>(call: Node<'c, '_>, react: React) -> Option<&'c str> {
    let callee = call.get("callee").filter(|callee| callee.is(Kind::MemberExpression))?;
    let method = callee.get("property").filter(|property| property.is(Kind::Identifier))?.name()?;
    let position = match method {
        "every" | "filter" | "find" | "findIndex" | "flatMap" | "forEach" | "map" | "some" => 1,
        "reduce" | "reduceRight" => 2,
        _ => return None,
    };
    // `React.Children.map(children, callback)`
    let object = callee.get("object")?;
    let is_react_children = matches!(method, "map" | "forEach")
        && (object.name() == Some("Children") || object.object_name() == Some(react.pragma()));
    call.nodes("arguments")
        .nth(usize::from(is_react_children))
        .filter(|callback| callback.kind().is_function_like_expression())?
        .nodes("params")
        .nth(position)?
        .name()
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoArrayIndexKey>();
}
