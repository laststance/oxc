use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{
        source_code::is_whitespace,
        utils::{
            react::{Kind, Node},
            react_presence::may_have_elements,
        },
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoAdjacentInlineElements;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows inline elements next to each other without a space between them.
    ///
    /// ### Why is this bad?
    ///
    /// The browser shows such elements without a gap, so the end of one word sticks to the next.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// const element = <div><a></a><a></a></div>;
    /// const call = React.createElement("div", null, [React.createElement("a"), React.createElement("span")]);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// const element = <div><a></a> <a></a></div>;
    /// const blocks = <div><div></div><div></div></div>;
    /// ```
    NoAdjacentInlineElements,
    react,
    style,
    version = "1.100.0",
    short_description = "Disallow inline elements without a space between them.",
);

const INLINE_NAMES: [&str; 32] = [
    "a", "b", "big", "i", "small", "tt", "abbr", "acronym", "cite", "code", "dfn", "em", "kbd",
    "strong", "samp", "time", "var", "bdo", "br", "img", "map", "object", "q", "script", "span",
    "sub", "sup", "button", "input", "label", "select", "textarea",
];

impl Rule for NoAdjacentInlineElements {
    fn run_once(&self, ctx: &LintContext) {
        if !may_have_elements(ctx) {
            return;
        }
        let react = ctx.react();
        for node in react.nodes_of([Kind::JSXElement, Kind::CallExpression]) {
            let has_adjacent = match node.kind() {
                Kind::JSXElement => has_adjacent_inline(node.list("children")),
                Kind::CallExpression if react.is_create_element(node) => node
                    .nodes("arguments")
                    .nth(2)
                    .is_some_and(|children| has_adjacent_inline(children.list("elements"))),
                _ => false,
            };
            if has_adjacent {
                ctx.diagnostic(
                    OxcDiagnostic::warn("Child elements which render as inline HTML elements should be separated by a space or wrapped in block level elements.")
                        .with_label(node.span()),
                );
            }
        }
    }
}

fn has_adjacent_inline<'c, 'a: 'c>(children: impl Iterator<Item = Option<Node<'c, 'a>>>) -> bool {
    let mut is_previous_inline = false;
    for child in children {
        let is_inline = child.is_some_and(is_inline);
        if is_previous_inline && is_inline {
            return true;
        }
        is_previous_inline = is_inline;
    }
    false
}

/// Whether a child is an inline element, or a string without a space at its start and end.
fn is_inline(child: Node) -> bool {
    let is_inline_name = |name: Option<&str>| name.is_some_and(|name| INLINE_NAMES.contains(&name));
    match child.kind() {
        Kind::Literal => {
            let text = child.value().to_text();
            !text.starts_with(is_whitespace) && !text.ends_with(is_whitespace)
        }
        Kind::JSXElement => is_inline_name(
            child.get("openingElement").and_then(|opening| opening.get("name")?.name()),
        ),
        // The original takes any call with such a name for `createElement`
        Kind::CallExpression => {
            child.nodes("arguments").next().is_some_and(|tag| is_inline_name(tag.value().as_str()))
        }
        _ => false,
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoAdjacentInlineElements>();
}
