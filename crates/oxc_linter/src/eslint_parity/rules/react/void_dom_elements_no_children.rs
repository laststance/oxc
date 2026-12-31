use rustc_hash::FxHashSet;

use oxc_ast::{
    AstKind,
    ast::{
        Argument, CallExpression, Expression, JSXAttributeItem, JSXAttributeName, JSXElement,
        JSXElementName, ObjectPropertyKind, PropertyKey,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        js_text::js_text,
        react::{Kind, may_be_create_element},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct VoidDomElementsNoChildren;

const VOID_ELEMENTS: [&str; 16] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "keygen", "link", "menuitem",
    "meta", "param", "source", "track", "wbr",
];

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows children of void elements such as `<img>` and `<br>`.
    ///
    /// ### Why is this bad?
    ///
    /// React throws for them.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <br>Children</br>
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <br />
    /// ```
    VoidDomElementsNoChildren,
    react,
    correctness,
    version = "1.100.0",
    short_description = "Disallow children of void DOM elements.",
);

fn report(element: &str, span: Span, ctx: &LintContext) {
    let message = format!("Void DOM element <{element} /> cannot receive children.");
    ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
}

/// Whether a prop with this name gives an element its content.
fn is_content_prop(name: &str) -> bool {
    matches!(name, "children" | "dangerouslySetInnerHTML")
}

fn check_element(element: &JSXElement, ctx: &LintContext) {
    let name = match &element.opening_element.name {
        JSXElementName::Identifier(name) => name.name.as_str(),
        JSXElementName::IdentifierReference(name) => name.name.as_str(),
        _ => return,
    };
    if !VOID_ELEMENTS.contains(&name) {
        return;
    }
    if !element.children.is_empty() {
        report(name, element.span, ctx);
    }
    // Reported a second time for an attribute
    let has_content = element.opening_element.attributes.iter().any(|item| {
        matches!(
            item,
            JSXAttributeItem::Attribute(attribute) if matches!(
                &attribute.name,
                JSXAttributeName::Identifier(attribute) if is_content_prop(&attribute.name)
            )
        )
    });
    if has_content {
        report(name, element.span, ctx);
    }
}

/// The void element that a call creates and how often the call is reported, if it does call
/// `createElement`.
fn check_call(call: &CallExpression) -> Option<(&'static str, usize)> {
    let Expression::StringLiteral(literal) =
        call.arguments.first().and_then(Argument::as_expression)?.without_parentheses()
    else {
        return None;
    };
    let name = js_text(literal.value);
    let element = VOID_ELEMENTS.into_iter().find(|element| *element == name)?;
    let Expression::ObjectExpression(props) =
        call.arguments.get(1).and_then(Argument::as_expression)?.without_parentheses()
    else {
        return None;
    };
    // `name` of the key, which a computed `[children]` has too
    let has_content = props.properties.iter().any(|property| {
        let key = match property {
            ObjectPropertyKind::ObjectProperty(property) => &property.key,
            ObjectPropertyKind::MethodProperty(method) => &method.key,
            ObjectPropertyKind::SpreadProperty(_) => return false,
        };
        match key {
            PropertyKey::StaticIdentifier(name) => is_content_prop(&name.name),
            PropertyKey::PrivateIdentifier(name) => is_content_prop(&name.name),
            key => matches!(
                key.as_expression().map(Expression::without_parentheses),
                Some(Expression::Identifier(name)) if is_content_prop(&name.name)
            ),
        }
    });
    let reports = usize::from(call.arguments.len() > 2) + usize::from(has_content);
    (reports > 0).then_some((element, reports))
}

impl Rule for VoidDomElementsNoChildren {
    fn run_once(&self, ctx: &LintContext) {
        let mut calls = FxHashSet::default();
        for node in ctx.nodes() {
            match node.kind() {
                AstKind::JSXElement(element) => check_element(element, ctx),
                AstKind::CallExpression(call) if may_be_create_element(&call.callee) => {
                    if let Some((element, reports)) = check_call(call) {
                        calls.insert((call.span, element, reports));
                    }
                }
                _ => {}
            }
        }
        if calls.is_empty() {
            return;
        }
        let react = ctx.react();
        for node in react.nodes().filter(|node| node.is(Kind::CallExpression)) {
            let Some((span, element, reports)) =
                calls.iter().find(|(span, ..)| *span == node.span())
            else {
                continue;
            };
            if react.is_create_element(node) {
                for _ in 0..*reports {
                    report(element, *span, ctx);
                }
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<VoidDomElementsNoChildren>();
}
