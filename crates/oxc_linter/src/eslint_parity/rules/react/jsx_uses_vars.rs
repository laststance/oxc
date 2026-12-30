use oxc_ast::{
    AstKind,
    ast::{JSXElementName, JSXMemberExpression, JSXMemberExpressionObject},
};
use oxc_macros::declare_oxc_lint;
use oxc_str::Ident;

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct JsxUsesVars;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Marks a variable that JSX names as used, so that `no-unused-vars` does not report it.
    /// It never reports anything.
    ///
    /// ### Why is this bad?
    ///
    /// Without it, ESLint calls a component unused that only appears as a tag. This also holds for
    /// a component that renders itself.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for `no-unused-vars` with this rule:
    /// ```jsx
    /// const Hello = () => <div />;
    /// ```
    ///
    /// Examples of **correct** code for `no-unused-vars` with this rule:
    /// ```jsx
    /// const Hello = () => <div />;
    /// render(<Hello />);
    /// ```
    JsxUsesVars,
    react,
    correctness,
    version = "1.100.0",
    short_description = "Mark variables that JSX names as used.",
);

/// The leftmost name of `a.b.c`, or `None` for `this.b`.
fn root_name<'a>(member: &JSXMemberExpression<'a>) -> Option<Ident<'a>> {
    match &member.object {
        JSXMemberExpressionObject::IdentifierReference(identifier) => Some(identifier.name),
        JSXMemberExpressionObject::MemberExpression(member) => root_name(member),
        JSXMemberExpressionObject::ThisExpression(_) => None,
    }
}

impl Rule for JsxUsesVars {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        // A lowercase tag is an HTML element, and a `a:b` tag names no variable
        let name = match &element.name {
            JSXElementName::IdentifierReference(identifier) => Some(identifier.name)
                .filter(|name| !name.as_str().starts_with(|char: char| char.is_ascii_lowercase())),
            JSXElementName::MemberExpression(member) => root_name(member),
            _ => None,
        };
        if let Some(name) = name {
            ctx.mark_variable_as_used(&name, node);
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxUsesVars>();
}
