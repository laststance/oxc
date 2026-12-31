use oxc_ast::{AstKind, ast::BindingPattern};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::react::{Kind, Node},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoObjectTypeAsDefaultProp;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a new object, array or function as the default of a destructured prop.
    ///
    /// ### Why is this bad?
    ///
    /// The default is another value on every render, which can render in an endless loop.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function Component({ items = [] }) {
    ///   return <List items={items} />;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// const emptyItems = [];
    /// function Component({ items = emptyItems }) {
    ///   return <List items={items} />;
    /// }
    /// ```
    NoObjectTypeAsDefaultProp,
    react,
    perf,
    version = "1.100.0",
    short_description = "Disallow referential-type values as default props.",
);

/// What the message calls a default value that is new on every render.
fn forbidden_type(value: Node) -> Option<&'static str> {
    Some(match value.kind() {
        Kind::Literal if value.has("regex") => "regex literal",
        Kind::CallExpression
            if value.get("callee").is_some_and(|callee| {
                callee.is(Kind::Identifier) && callee.name() == Some("Symbol")
            }) =>
        {
            "Symbol literal"
        }
        Kind::ArrowFunctionExpression => "arrow function",
        Kind::FunctionExpression => "function expression",
        Kind::ObjectExpression => "object literal",
        Kind::ArrayExpression => "array literal",
        Kind::ClassExpression => "class expression",
        Kind::NewExpression => "construction expression",
        Kind::JSXElement => "JSX element",
        _ => return None,
    })
}

impl Rule for NoObjectTypeAsDefaultProp {
    fn run_once(&self, ctx: &LintContext) {
        // Finding the components reads the whole file, so only do it if a pattern has a default
        let has_default = ctx.nodes().iter().any(|node| {
            matches!(node.kind(), AstKind::ObjectPattern(pattern) if pattern.properties.iter().any(
                |property| matches!(property.value, BindingPattern::AssignmentPattern(_))
            ))
        });
        if !has_default || !ctx.may_have_components() {
            return;
        }
        let react = ctx.react();
        for component in react.components() {
            // Only the parameters of functions can be destructured
            let Some(pattern) = react.node(component.node).nodes("params").next() else { continue };
            if !pattern.is(Kind::ObjectPattern) {
                continue;
            }
            for property in pattern.nodes("properties").filter(|it| it.is(Kind::Property)) {
                let Some(default) =
                    property.get("value").filter(|value| value.is(Kind::AssignmentPattern))
                else {
                    continue;
                };
                let Some(forbidden) = default.get("right").and_then(forbidden_type) else {
                    continue;
                };
                // A key that is a string has no name, which the message prints as `undefined`
                let name = property.get("key").and_then(Node::name).unwrap_or("undefined");
                let message = format!(
                    "{name} has a/an {forbidden} as default prop. This could lead to potential infinite render loop in React. Use a variable reference instead of {forbidden}."
                );
                ctx.diagnostic(OxcDiagnostic::warn(message).with_label(default.span()));
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoObjectTypeAsDefaultProp>();
}
