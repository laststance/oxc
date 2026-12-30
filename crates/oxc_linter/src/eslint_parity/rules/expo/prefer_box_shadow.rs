use oxc_ast::{
    AstKind,
    ast::{Expression, ObjectPropertyKind, PropertyKey},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct PreferBoxShadow;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows the old React Native shadow properties.
    ///
    /// ### Why is this bad?
    ///
    /// `boxShadow` is one property that works the same on every platform, including web.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const styles = { card: { shadowColor: '#000', elevation: 3 } };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const styles = { card: { boxShadow: '0px 2px 4px #000' } };
    /// ```
    PreferBoxShadow,
    expo,
    style,
    version = "1.100.0",
    short_description = "Prefer `boxShadow` over the old shadow properties.",
);

impl Rule for PreferBoxShadow {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::ObjectExpression(object) = node.kind() else { return };
        for property in &object.properties {
            let (span, key) = match property {
                ObjectPropertyKind::ObjectProperty(property) => (property.span, &property.key),
                ObjectPropertyKind::MethodProperty(method) => (method.span, &method.key),
                ObjectPropertyKind::SpreadProperty(_) => continue,
            };
            // A computed `[elevation]` counts too, a quoted `'elevation'` does not
            let name = match key {
                PropertyKey::StaticIdentifier(identifier) => identifier.name,
                _ => match key.as_expression().map(Expression::without_parentheses) {
                    Some(Expression::Identifier(identifier)) => identifier.name,
                    _ => continue,
                },
            };
            if matches!(
                name.as_str(),
                "shadowColor" | "shadowOffset" | "shadowOpacity" | "shadowRadius" | "elevation"
            ) {
                ctx.diagnostic(OxcDiagnostic::warn("prefer box shadow").with_label(span));
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferBoxShadow>();
}
