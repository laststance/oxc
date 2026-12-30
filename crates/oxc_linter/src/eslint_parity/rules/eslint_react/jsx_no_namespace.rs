use oxc_ast::{AstKind, ast::JSXElementName};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct JsxNoNamespace;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows namespaced element names such as `ns:div`.
    ///
    /// ### Why is this bad?
    ///
    /// React does not support them.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <ns:component />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <component />
    /// ```
    JsxNoNamespace,
    eslint_react,
    correctness,
    version = "1.100.0",
    short_description = "Disallow namespaced JSX elements.",
);

impl Rule for JsxNoNamespace {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXElement(element) = node.kind() else { return };
        let JSXElementName::NamespacedName(name) = &element.opening_element.name else { return };
        let full = format!("{}:{}", name.namespace.name, name.name.name);
        ctx.diagnostic(
            OxcDiagnostic::warn(format!(
                "A React component '{full}' must not be in a namespace, as React does not support them."
            ))
            .with_label(name.span),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxNoNamespace>();
}
