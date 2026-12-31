use rustc_hash::FxHashMap;

use oxc_ast::{
    AstKind,
    ast::{Argument, Expression, JSXElementName},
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
pub struct NoNamespace;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows element names with a namespace.
    ///
    /// ### Why is this bad?
    ///
    /// React does not support namespaces.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <ns:TestComponent />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <TestComponent />
    /// ```
    NoNamespace,
    react,
    suspicious,
    version = "1.100.0",
    short_description = "Disallow namespaces in React elements.",
);

fn report(name: &str, span: Span, ctx: &LintContext) {
    let message = format!(
        "React component {name} must not be in a namespace, as React does not support them"
    );
    ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
}

impl Rule for NoNamespace {
    fn run_once(&self, ctx: &LintContext) {
        // Calls that are reported if they call `createElement`
        let mut calls: FxHashMap<Span, String> = FxHashMap::default();
        for node in ctx.nodes() {
            match node.kind() {
                AstKind::JSXOpeningElement(element) => {
                    if let JSXElementName::NamespacedName(name) = &element.name {
                        let name = format!("{}:{}", name.namespace.name, name.name.name);
                        report(&name, element.span, ctx);
                    }
                }
                AstKind::CallExpression(call) if may_be_create_element(&call.callee) => {
                    let first = call.arguments.first().and_then(Argument::as_expression);
                    if let Some(first) = first
                        && let Expression::StringLiteral(literal) = first.without_parentheses()
                    {
                        let name = js_text(literal.value);
                        if name.contains(':') {
                            calls.insert(call.span, name.into_owned());
                        }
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
            if let Some(name) = calls.get(&node.span())
                && react.is_create_element(node)
            {
                report(name, node.span(), ctx);
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoNamespace>();
}
