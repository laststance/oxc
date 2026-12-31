use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        js_text::js_trim,
        react::{Kind, Node},
        react_presence::may_have_elements,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct IframeMissingSandbox;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a `sandbox` attribute with valid values on every `iframe` element.
    ///
    /// ### Why is this bad?
    ///
    /// Without `sandbox`, the page in the frame can run scripts, open windows and move the page around it. With both `allow-scripts` and `allow-same-origin`, a page of the same origin can remove the attribute itself.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// const missing = <iframe src="https://example.com" />;
    /// const invalid = <iframe sandbox="foo" />;
    /// const both = <iframe sandbox="allow-scripts allow-same-origin" />;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// const empty = <iframe sandbox="" />;
    /// const scripts = <iframe sandbox="allow-scripts" />;
    /// ```
    IframeMissingSandbox,
    react,
    suspicious,
    version = "1.100.0",
    short_description = "Require the `sandbox` attribute on `iframe` elements.",
);

/// Values that the original knows for `sandbox`.
const ALLOWED_VALUES: [&str; 15] = [
    "",
    "allow-downloads-without-user-activation",
    "allow-downloads",
    "allow-forms",
    "allow-modals",
    "allow-orientation-lock",
    "allow-pointer-lock",
    "allow-popups",
    "allow-popups-to-escape-sandbox",
    "allow-presentation",
    "allow-same-origin",
    "allow-scripts",
    "allow-storage-access-by-user-activation",
    "allow-top-navigation",
    "allow-top-navigation-by-user-activation",
];

impl Rule for IframeMissingSandbox {
    fn run_once(&self, ctx: &LintContext) {
        if !may_have_elements(ctx) {
            return;
        }
        let react = ctx.react();
        for node in react.nodes_of([Kind::JSXOpeningElement, Kind::CallExpression]) {
            match node.kind() {
                Kind::JSXOpeningElement => {
                    if node.get("name").and_then(Node::name) != Some("iframe") {
                        continue;
                    }
                    let attributes = node.nodes("attributes").filter(|attribute| {
                        attribute.get("name").and_then(Node::name) == Some("sandbox")
                    });
                    check(node, attributes, ctx);
                }
                Kind::CallExpression if react.is_create_element(node) => {
                    let mut arguments = node.nodes("arguments");
                    let is_iframe = arguments.next().is_some_and(|tag| {
                        tag.is(Kind::Literal) && tag.value().as_str() == Some("iframe")
                    });
                    if !is_iframe {
                        continue;
                    }
                    let property = arguments.next().and_then(|props| {
                        props.nodes("properties").find(|property| {
                            property.is(Kind::Property)
                                && property.get("key").and_then(Node::name) == Some("sandbox")
                        })
                    });
                    check(node, property.into_iter(), ctx);
                }
                _ => {}
            }
        }
    }
}

/// Checks the `sandbox` attributes or property of an `iframe`, and reports if there is none.
fn check<'c, 'a: 'c>(
    iframe: Node<'c, 'a>,
    sandboxes: impl Iterator<Item = Node<'c, 'a>>,
    ctx: &LintContext,
) {
    let mut is_missing = true;
    for sandbox in sandboxes {
        is_missing = false;
        // The original only reads values that are written as a string
        if let Some(value) = sandbox.get("value").filter(|value| value.is(Kind::Literal))
            && let Some(text) = value.value().as_str()
        {
            check_value(iframe, text, ctx);
        }
    }
    if is_missing {
        report(iframe, "An iframe element is missing a sandbox attribute", ctx);
    }
}

/// `validateSandboxAttribute`
fn check_value(iframe: Node, text: &str, ctx: &LintContext) {
    let values: Vec<&str> = text.split(' ').map(js_trim).collect();
    for value in values.iter().filter(|value| !ALLOWED_VALUES.contains(value)) {
        let message =
            format!("An iframe element defines a sandbox attribute with invalid value \"{value}\"");
        report(iframe, message, ctx);
    }
    if values.contains(&"allow-scripts") && values.contains(&"allow-same-origin") {
        report(
            iframe,
            "An iframe element defines a sandbox attribute with both allow-scripts and allow-same-origin which is invalid",
            ctx,
        );
    }
}

fn report(iframe: Node, message: impl Into<std::borrow::Cow<'static, str>>, ctx: &LintContext) {
    ctx.diagnostic(OxcDiagnostic::warn(message).with_label(iframe.span()));
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<IframeMissingSandbox>();
}
