use oxc_ast::{AstKind, ast::PropertyKey};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ast_utils::{get_static_property_name, member_node_name},
        estree_nodes::member_expression,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoProto;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows the `__proto__` property.
    ///
    /// ### Why is this bad?
    ///
    /// `__proto__` is deprecated. `Object.getPrototypeOf` and `Object.setPrototypeOf` replace it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const prototype = object.__proto__;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const prototype = Object.getPrototypeOf(object);
    /// ```
    NoProto,
    eslint,
    restriction,
    version = "1.100.0",
    short_description = "Disallow the use of the `__proto__` property.",
);

/// Where the key of a property stands, without the parentheses of a computed key.
fn key_span(key: &PropertyKey) -> Span {
    key.as_expression().map_or_else(|| key.span(), |key| key.without_parentheses().span())
}

/// The key of a pattern property that is named `__proto__`.
fn proto_key(node: &AstNode) -> Option<Span> {
    match node.kind() {
        AstKind::BindingProperty(property) => (get_static_property_name(&property.key)?
            == "__proto__")
            .then(|| key_span(&property.key)),
        AstKind::AssignmentTargetPropertyProperty(property) => {
            (get_static_property_name(&property.name)? == "__proto__")
                .then(|| key_span(&property.name))
        }
        AstKind::AssignmentTargetPropertyIdentifier(property) => {
            (property.binding.name == "__proto__").then_some(property.binding.span)
        }
        _ => None,
    }
}

impl Rule for NoProto {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if !matches!(
            node.kind(),
            AstKind::StaticMemberExpression(_)
                | AstKind::ComputedMemberExpression(_)
                | AstKind::TSQualifiedName(_)
                | AstKind::BindingProperty(_)
                | AstKind::AssignmentTargetPropertyProperty(_)
                | AstKind::AssignmentTargetPropertyIdentifier(_)
        ) {
            return;
        }
        let span = if member_node_name(node).as_deref() == Some("__proto__") {
            // A qualified name is a member only in `implements` and in the `extends` of an interface
            member_expression(node, ctx).map(|member| member.span)
        } else {
            proto_key(node)
        };
        if let Some(span) = span {
            ctx.diagnostic(
                OxcDiagnostic::warn("The '__proto__' property is deprecated.").with_label(span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoProto>();
}
