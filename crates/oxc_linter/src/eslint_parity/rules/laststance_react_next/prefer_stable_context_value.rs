use oxc_ast::{
    AstKind,
    ast::{Expression, JSXAttributeItem, JSXAttributeName, JSXAttributeValue, JSXElementName},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct PreferStableContextValue;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows an object, array or function literal as the `value` of a `Context.Provider`.
    ///
    /// ### Why is this bad?
    ///
    /// A literal is a new reference on every render, so every consumer of the context renders
    /// again, even if nothing changed.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <UserContext.Provider value={{ name }}>{children}</UserContext.Provider>
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// const value = useMemo(() => ({ name }), [name]);
    /// <UserContext.Provider value={value}>{children}</UserContext.Provider>
    /// ```
    PreferStableContextValue,
    laststance_react_next,
    perf,
    version = "1.100.0",
    short_description = "Disallow literals as the `value` of a `Context.Provider`.",
);

impl Rule for PreferStableContextValue {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        let JSXElementName::MemberExpression(member) = &element.name else { return };
        if member.property.name != "Provider" {
            return;
        }
        // The original checks every `value` attribute, not only the last one
        for attribute in &element.attributes {
            let JSXAttributeItem::Attribute(attribute) = attribute else { continue };
            let JSXAttributeName::Identifier(name) = &attribute.name else { continue };
            if name.name != "value" {
                continue;
            }
            let Some(JSXAttributeValue::ExpressionContainer(container)) = &attribute.value else {
                continue;
            };
            let Some(expression) = container.expression.as_expression() else { continue };
            let kind = match expression.without_parentheses() {
                Expression::ObjectExpression(_) => "object",
                Expression::ArrayExpression(_) => "array",
                Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_) => {
                    "function"
                }
                _ => continue,
            };
            ctx.diagnostic(
                OxcDiagnostic::warn(format!(
                    "Avoid passing a new {kind} literal to Context.Provider \"value\" on each render. Wrap it in useMemo/useCallback to provide a stable reference and prevent unnecessary context consumers re-rendering."
                ))
                .with_label(attribute.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferStableContextValue>();
}
