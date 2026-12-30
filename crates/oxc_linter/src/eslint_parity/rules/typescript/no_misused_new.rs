use oxc_ast::{
    AstKind,
    ast::{Expression, MethodDefinitionType, PropertyKey, TSType, TSTypeAnnotation, TSTypeName},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct NoMisusedNew;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a method `new` in a class that returns the class, a construct signature in an
    /// interface that returns the interface, and a method signature named `constructor`.
    ///
    /// ### Why is this bad?
    ///
    /// None of these declare what the writer meant. A class is built by its `constructor`, and an
    /// interface cannot be built.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// interface I {
    ///   new (): I;
    ///   constructor(): void;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// class C {
    ///   constructor() {}
    /// }
    /// ```
    NoMisusedNew,
    typescript,
    correctness,
    version = "1.100.0",
    short_description = "Enforce valid definition of `new` and `constructor`.",
);

const CLASS_MESSAGE: &str = "Class cannot have method named `new`.";
const INTERFACE_MESSAGE: &str = "Interfaces cannot be constructed, only classes.";

impl Rule for NoMisusedNew {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::MethodDefinition(method) => {
                // ESTree names both `new` and `#new` with `key.name`
                let is_new = matches!(&method.key, PropertyKey::StaticIdentifier(id) if id.name == "new")
                    || matches!(&method.key, PropertyKey::PrivateIdentifier(id) if id.name == "new");
                // Only a method without a body counts
                if !is_new
                    || method.r#type != MethodDefinitionType::MethodDefinition
                    || method.value.body.is_some()
                {
                    return;
                }
                let class = ctx.nodes().parent_node(ctx.nodes().parent_id(node.id()));
                let AstKind::Class(class) = class.kind() else { return };
                if class.id.as_ref().is_some_and(|id| {
                    returns(method.value.return_type.as_deref(), id.name.as_str())
                }) {
                    report(ctx, CLASS_MESSAGE, method.span);
                }
            }
            AstKind::TSConstructSignatureDeclaration(signature) => {
                if !matches!(ctx.nodes().parent_kind(node.id()), AstKind::TSInterfaceBody(_)) {
                    return;
                }
                let interface = ctx.nodes().parent_node(ctx.nodes().parent_id(node.id()));
                let AstKind::TSInterfaceDeclaration(interface) = interface.kind() else { return };
                if returns(signature.return_type.as_deref(), interface.id.name.as_str()) {
                    report(ctx, INTERFACE_MESSAGE, signature.span);
                }
            }
            AstKind::TSMethodSignature(signature) => {
                // `[constructor]` counts too, its key is an identifier
                let is_constructor = match &signature.key {
                    PropertyKey::StaticIdentifier(id) => id.name == "constructor",
                    key => matches!(
                        key.as_expression().map(Expression::without_parentheses),
                        Some(Expression::Identifier(id)) if id.name == "constructor"
                    ),
                };
                if is_constructor {
                    report(ctx, INTERFACE_MESSAGE, signature.span);
                }
            }
            _ => {}
        }
    }
}

/// Whether the return type is a reference to the plain name.
fn returns(return_type: Option<&TSTypeAnnotation>, name: &str) -> bool {
    return_type.is_some_and(|annotation| {
        matches!(
            annotation.type_annotation.without_parenthesized(),
            TSType::TSTypeReference(reference)
                if matches!(&reference.type_name, TSTypeName::IdentifierReference(id) if id.name == name)
        )
    })
}

fn report(ctx: &LintContext, message: &'static str, span: Span) {
    ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoMisusedNew>();
}
