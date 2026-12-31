use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{
        source_code::{is_line_break, is_whitespace},
        utils::{
            js_text::decode_jsx,
            react::{Kind, Node, React},
        },
    },
    rule::Rule,
};

const DANGER: &str = "dangerouslySetInnerHTML";

#[derive(Debug, Default, Clone)]
pub struct NoDangerWithChildren;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows an element that has both children and `dangerouslySetInnerHTML`.
    ///
    /// ### Why is this bad?
    ///
    /// Both set the content of the element, so React throws an error when it renders one that has the two.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <div dangerouslySetInnerHTML={{ __html: "HTML" }}>Children</div>;
    /// React.createElement("div", { dangerouslySetInnerHTML: { __html: "HTML" } }, "Children");
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <div dangerouslySetInnerHTML={{ __html: "HTML" }} />;
    /// <div>Children</div>;
    /// ```
    NoDangerWithChildren,
    react,
    correctness,
    version = "1.100.0",
    short_description = "Disallow children next to `dangerouslySetInnerHTML`.",
);

impl Rule for NoDangerWithChildren {
    fn run_once(&self, ctx: &LintContext) {
        let react = ctx.react();
        for node in react.nodes_of([Kind::JSXElement, Kind::CallExpression]) {
            let has_both = match node.kind() {
                Kind::JSXElement => {
                    // The original only looks at the first child
                    let first = node.nodes("children").next();
                    (first.is_some_and(|child| !is_blank_line(react, child))
                        || has_attribute(react, node, "children"))
                        && has_attribute(react, node, DANGER)
                }
                Kind::CallExpression => is_call_with_both(react, node),
                _ => false,
            };
            if has_both {
                ctx.diagnostic(
                    OxcDiagnostic::warn(
                        "Only set one of `children` or `props.dangerouslySetInnerHTML`",
                    )
                    .with_label(node.span()),
                );
            }
        }
    }
}

/// `isLineBreak`: whether a child is only space, with a line break in it.
fn is_blank_line(react: React, child: Node) -> bool {
    child.is(Kind::JSXText)
        && child.text().contains(is_line_break)
        && decode_jsx(child.text(), true, react.is_typescript()).chars().all(is_whitespace)
}

/// Whether `a.createElement("div", props, ...)` has both. The original takes any object for React.
fn is_call_with_both(react: React, call: Node) -> bool {
    let is_create_element =
        call.get("callee").is_some_and(|callee| callee.property_name() == Some("createElement"));
    let Some(props) = call.nodes("arguments").nth(1).filter(|_| is_create_element) else {
        return false;
    };
    let props = props
        .name()
        .filter(|_| props.is(Kind::Identifier))
        .and_then(|name| react.variable_value(call, name))
        .unwrap_or(props);
    has_prop(react, props, DANGER, &[])
        && (call.count("arguments") > 2 || has_prop(react, props, "children", &[]))
}

/// `findJsxProp`: whether an element has a prop, also from an object that it spreads.
fn has_attribute(react: React, element: Node, name: &str) -> bool {
    let Some(opening) = element.get("openingElement") else { return false };
    opening.nodes("attributes").any(|attribute| match attribute.get("argument") {
        Some(argument) => argument
            .name()
            .and_then(|variable| react.variable_value(element, variable))
            .is_some_and(|object| has_prop(react, object, name, &[])),
        None => attribute.get("name").and_then(Node::name) == Some(name),
    })
}

/// `findObjectProp`: whether an object has a prop, also from a variable that it spreads.
///
/// @param `path` - Variables that led to the object. A spread can name one of them again.
fn has_prop(react: React, object: Node, name: &str, path: &[&str]) -> bool {
    object.nodes("properties").any(|property| match property.get("argument") {
        Some(argument) => argument
            .name()
            .filter(|variable| !path.contains(variable))
            .and_then(|variable| Some((variable, react.variable_value(object, variable)?)))
            .is_some_and(|(variable, value)| {
                has_prop(react, value, name, &[path, &[variable]].concat())
            }),
        None => property.get("key").and_then(Node::name) == Some(name),
    })
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoDangerWithChildren>();
}
