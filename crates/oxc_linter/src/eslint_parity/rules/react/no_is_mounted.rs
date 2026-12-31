use oxc_ast::{
    AstKind,
    ast::{Expression, MethodDefinitionType},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct NoIsMounted;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows calls of `this.isMounted` in methods.
    ///
    /// ### Why is this bad?
    ///
    /// `isMounted` hides leaks, and classes of ES6 do not have it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// var Hello = createReactClass({
    ///   componentDidUpdate: function () {
    ///     if (this.isMounted()) {}
    ///   }
    /// });
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// var Hello = createReactClass({
    ///   componentDidUpdate: function () {}
    /// });
    /// ```
    NoIsMounted,
    react,
    correctness,
    version = "1.100.0",
    short_description = "Disallow `isMounted`.",
);

/// Whether the callee is `this.isMounted`, in one of the ways that ESTree calls a member with a
/// name.
fn is_this_is_mounted(callee: &Expression) -> bool {
    let (object, name) = match callee {
        Expression::StaticMemberExpression(member) => {
            (&member.object, member.property.name.as_str())
        }
        // `this[isMounted]` has a name too
        Expression::ComputedMemberExpression(member) => {
            match member.expression.without_parentheses() {
                Expression::Identifier(property) => (&member.object, property.name.as_str()),
                _ => return false,
            }
        }
        Expression::PrivateFieldExpression(member) => (&member.object, member.field.name.as_str()),
        _ => return false,
    };
    name == "isMounted" && matches!(object.without_parentheses(), Expression::ThisExpression(_))
}

/// Whether ESTree calls the node a `Property` or a `MethodDefinition`.
fn is_property_or_method(node: AstKind) -> bool {
    match node {
        AstKind::ObjectProperty(_)
        | AstKind::ObjectMethodProperty(_)
        | AstKind::BindingProperty(_)
        | AstKind::AssignmentTargetPropertyIdentifier(_)
        | AstKind::AssignmentTargetPropertyProperty(_) => true,
        AstKind::MethodDefinition(method) => {
            method.r#type == MethodDefinitionType::MethodDefinition
        }
        _ => false,
    }
}

impl Rule for NoIsMounted {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::CallExpression(call) = node.kind() else { return };
        let callee = call.callee.without_parentheses();
        if is_this_is_mounted(callee)
            && ctx.nodes().ancestor_kinds(node.id()).any(is_property_or_method)
        {
            ctx.diagnostic(OxcDiagnostic::warn("Do not use isMounted").with_label(callee.span()));
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoIsMounted>();
}
