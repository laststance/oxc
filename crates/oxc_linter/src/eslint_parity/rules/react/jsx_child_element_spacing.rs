use oxc_ast::{
    AstKind,
    ast::{JSXChild, JSXElementName},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{source_code::is_whitespace, utils::js_text::jsx_child_text},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct JsxChildElementSpacing;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports a line break next to an inline element that leaves unclear whether there is a space.
    ///
    /// ### Why is this bad?
    ///
    /// JSX drops a line break between text and an element, so the words run together on screen.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <div>
    ///   Here is a
    ///   <a>link</a>
    /// </div>;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <div>
    ///   Here is a <a>link</a>
    /// </div>;
    /// ```
    JsxChildElementSpacing,
    react,
    style,
    version = "1.100.0",
    short_description = "Disallow ambiguous spacing around inline elements.",
);

/// The name of a child that is an inline HTML element, which the message shows.
fn inline_name<'a>(child: &JSXChild<'a>) -> Option<&'a str> {
    let JSXChild::Element(element) = child else { return None };
    let name = match &element.opening_element.name {
        JSXElementName::Identifier(name) => name.name.as_str(),
        JSXElementName::IdentifierReference(name) => name.name.as_str(),
        _ => return None,
    };
    matches!(
        name,
        "a" | "abbr"
            | "acronym"
            | "b"
            | "bdo"
            | "big"
            | "button"
            | "cite"
            | "code"
            | "dfn"
            | "em"
            | "i"
            | "img"
            | "input"
            | "kbd"
            | "label"
            | "map"
            | "object"
            | "q"
            | "samp"
            | "script"
            | "select"
            | "small"
            | "span"
            | "strong"
            | "sub"
            | "sup"
            | "textarea"
            | "tt"
            | "var"
    )
    .then_some(name)
}

impl Rule for JsxChildElementSpacing {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let children = match node.kind() {
            AstKind::JSXElement(element) => &element.children,
            AstKind::JSXFragment(fragment) => &fragment.children,
            _ => return,
        };
        for (index, child) in children.iter().enumerate() {
            let JSXChild::Text(text) = child else { continue };
            let previous = index.checked_sub(1).map(|index| &children[index]);
            let next = children.get(index + 1);
            // Every neighbor has to be an inline element, and there has to be one
            if (previous.is_none() && next.is_none())
                || previous.is_some_and(|child| inline_name(child).is_none())
                || next.is_some_and(|child| inline_name(child).is_none())
            {
                continue;
            }
            let value = jsx_child_text(text, ctx);
            let report = |place: &str, name: &str, at: u32| {
                let message = format!("Ambiguous spacing {place} element {name}");
                ctx.diagnostic(OxcDiagnostic::warn(message).with_label(Span::empty(at)));
            };
            // `/^\s*\n\s*\S/` and `/\S\s*\n\s*$/`
            let after_line_break = value.trim_start_matches(is_whitespace);
            let before_line_break = value.trim_end_matches(is_whitespace);
            if let Some(previous) = previous
                && let Some(name) = inline_name(previous)
                && !after_line_break.is_empty()
                && value[..value.len() - after_line_break.len()].contains('\n')
            {
                report("after previous", name, previous.span().end);
            } else if let Some(next) = next
                && let Some(name) = inline_name(next)
                && !before_line_break.is_empty()
                && value[before_line_break.len()..].contains('\n')
            {
                report("before next", name, next.span().start);
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxChildElementSpacing>();
}
