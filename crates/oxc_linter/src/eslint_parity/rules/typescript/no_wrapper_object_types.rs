use oxc_ast::{AstKind, ast::TSTypeName};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode, context::LintContext,
    eslint_parity::utils::typescript::is_reference_to_global_function, rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoWrapperObjectTypes;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows the types `BigInt`, `Boolean`, `Number`, `Object`, `String` and `Symbol`.
    ///
    /// ### Why is this bad?
    ///
    /// They name the wrapper objects. Values such as `'text'` have the lower-case types.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// let count: Number;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// let count: number;
    /// ```
    NoWrapperObjectTypes,
    typescript,
    correctness,
    fix = fix,
    version = "1.100.0",
    short_description = "Disallow using confusing built-in primitive class wrappers.",
);

impl Rule for NoWrapperObjectTypes {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let (type_name, can_fix) = match node.kind() {
            AstKind::TSTypeReference(reference) => (&reference.type_name, true),
            AstKind::TSClassImplements(implements) => (&implements.expression, false),
            AstKind::TSInterfaceHeritage(heritage) => (&heritage.type_name, false),
            _ => return,
        };
        let TSTypeName::IdentifierReference(name) = type_name else { return };
        let preferred = match name.name.as_str() {
            "BigInt" => "bigint",
            "Boolean" => "boolean",
            "Number" => "number",
            "Object" => "object",
            "String" => "string",
            "Symbol" => "symbol",
            _ => return,
        };
        if !is_reference_to_global_function(&name.name, node.id(), name.span, ctx) {
            return;
        }
        let diagnostic = OxcDiagnostic::warn(format!(
            "Prefer using the primitive `{preferred}` as a type name, rather than the upper-cased `{}`.",
            name.name
        ))
        .with_label(name.span);
        if can_fix {
            ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(name.span, preferred));
        } else {
            ctx.diagnostic(diagnostic);
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoWrapperObjectTypes>();
}
