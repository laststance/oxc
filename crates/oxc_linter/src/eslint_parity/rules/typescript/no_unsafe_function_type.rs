use oxc_ast::{AstKind, ast::TSTypeName};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode, context::LintContext,
    eslint_parity::utils::typescript::is_reference_to_global_function, rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUnsafeFunctionType;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows the built-in type `Function`.
    ///
    /// ### Why is this bad?
    ///
    /// It accepts every function and says nothing about its parameters or result.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// let callback: Function;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// let callback: () => void;
    /// ```
    NoUnsafeFunctionType,
    typescript,
    pedantic,
    version = "1.100.0",
    short_description = "Disallow using the unsafe built-in Function type.",
);

impl Rule for NoUnsafeFunctionType {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let type_name = match node.kind() {
            AstKind::TSTypeReference(reference) => &reference.type_name,
            AstKind::TSClassImplements(implements) => &implements.expression,
            AstKind::TSInterfaceHeritage(heritage) => &heritage.type_name,
            _ => return,
        };
        let TSTypeName::IdentifierReference(name) = type_name else { return };
        if name.name == "Function"
            && is_reference_to_global_function(&name.name, node.id(), name.span, ctx)
        {
            ctx.diagnostic(
                OxcDiagnostic::warn(
                    "The `Function` type accepts any function-like value.\nPrefer explicitly defining any function parameters and return type.",
                )
                .with_label(name.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnsafeFunctionType>();
}
