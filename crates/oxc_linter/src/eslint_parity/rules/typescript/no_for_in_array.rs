use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;
use oxc_type_aware::{
    checker::{Checker, Type, TypeFlags},
    core::P,
};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ts_api_utils::{is_type_flag_set, number_index_type},
        typescript::{constrained_type_of, get_for_statement_head_loc},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoForInArray;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `for…in` loops over arrays and values like them.
    ///
    /// ### Why is this bad?
    ///
    /// The loop gives each index as a string, skips holes, and can visit other properties too.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// const names = ['Ada', 'Grace'];
    /// for (const index in names) {
    ///   console.log(names[index]);
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// const names = ['Ada', 'Grace'];
    /// for (const name of names) {
    ///   console.log(name);
    /// }
    /// ```
    NoForInArray,
    typescript,
    correctness,
    tokens,
    types,
    version = "1.100.0",
    short_description = "Disallow iterating over an array with a for-in loop.",
);

impl Rule for NoForInArray {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::ForInStatement(statement) = node.kind() else { return };
        let types = ctx.types();
        let ty = constrained_type_of(types, &statement.right);
        if !is_array_like(&mut types.checker(), ty) {
            return;
        }
        let head =
            get_for_statement_head_loc(&ctx.source_code(), statement.span, statement.body.span());
        ctx.diagnostic(OxcDiagnostic::warn("For-in loops over arrays skips holes, returns indices as strings, and may visit the prototype chain or other enumerable properties. Use a more robust iteration method such as for-of or array.forEach instead.").with_label(head));
    }
}

/// Whether a part of the type has indexes that are numbers and a `length`.
fn is_array_like(checker: &mut Checker, ty: P<Type>) -> bool {
    if ty.is_union() || ty.is_intersection() {
        return ty.types().iter().any(|part| is_array_like(checker, *part));
    }
    if number_index_type(checker, ty).is_none() {
        return false;
    }
    let Some(length) = checker.get_property_of_type(ty, "length") else { return false };
    is_type_flag_set(checker.get_type_of_symbol(length), TypeFlags::NumberLike)
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoForInArray>();
}
