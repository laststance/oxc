use oxc_ast::{
    AstKind,
    ast::{MethodDefinitionKind, MethodDefinitionType, ObjectMethodKind, PropertyKey},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::AstNode;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        ast_utils::get_static_property_name,
        eslint_a::is_property_descriptor,
        estree_nodes::{is_expression, is_function, parent},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoSetterReturn;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a setter that returns a value.
    ///
    /// ### Why is this bad?
    ///
    /// The value is thrown away, so it is often a mistake.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// var foo = { set a(value) { this.val = value; return value; } };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// var foo = { set a(value) { this.val = value; } };
    /// ```
    NoSetterReturn,
    eslint,
    correctness,
    version = "1.100.0",
    short_description = "Disallow returning values from setters.",
);

/// Whether the property `set` belongs to a property descriptor.
fn is_setter_of_descriptor<'a>(
    property: &AstNode<'a>,
    key: &PropertyKey<'a>,
    ctx: &LintContext<'a>,
) -> bool {
    get_static_property_name(key).is_some_and(|name| name == "set") && {
        let object = parent(property.id(), ctx);
        matches!(object.kind(), AstKind::ObjectExpression(_)) && is_property_descriptor(object, ctx)
    }
}

/// Whether the function is a setter of a class, of an object or of a property descriptor.
fn is_setter<'a>(node: &AstNode<'a>, ctx: &LintContext<'a>) -> bool {
    let id = node.id();
    let around = parent(id, ctx);
    match around.kind() {
        AstKind::ObjectMethodProperty(property) if property.value.node_id.get() == id => {
            property.kind == ObjectMethodKind::Set
                || is_setter_of_descriptor(around, &property.key, ctx)
        }
        AstKind::MethodDefinition(method) => {
            method.kind == MethodDefinitionKind::Set
                && method.r#type == MethodDefinitionType::MethodDefinition
                && method.value.node_id.get() == id
        }
        AstKind::ObjectProperty(property) if is_expression(&property.value, id) => {
            is_setter_of_descriptor(around, &property.key, ctx)
        }
        _ => false,
    }
}

fn report(span: Span, ctx: &LintContext) {
    ctx.diagnostic(OxcDiagnostic::warn("Setter cannot return a value.").with_label(span));
}

impl Rule for NoSetterReturn {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            // The body of `foo => bar` is returned
            AstKind::ArrowFunctionExpression(arrow) => {
                if let Some(body) = arrow.body.as_expression()
                    && is_setter(node, ctx)
                {
                    report(body.without_parentheses().span(), ctx);
                }
            }
            AstKind::ReturnStatement(statement) if statement.argument.is_some() => {
                let function =
                    ctx.nodes().ancestors(node.id()).find(|around| is_function(around.kind()));
                if function.is_some_and(|function| is_setter(function, ctx)) {
                    report(statement.span, ctx);
                }
            }
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoSetterReturn>();
}
