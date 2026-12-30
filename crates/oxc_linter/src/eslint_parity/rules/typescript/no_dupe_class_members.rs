use oxc_ast::{AstKind, ast::PropertyKey};
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode, context::LintContext,
    eslint_parity::utils::typescript_extends_b::check_duplicate_members, rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoDupeClassMembers;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows two class members of one name. Overload signatures and computed names do not
    /// count.
    ///
    /// ### Why is this bad?
    ///
    /// The last one silently replaces the others.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// class A {
    ///   foo() {}
    ///   foo() {}
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// class A {
    ///   foo(a: string): void;
    ///   foo(a: number): void;
    ///   foo(a: any) {}
    /// }
    /// ```
    NoDupeClassMembers,
    typescript,
    correctness,
    version = "1.100.0",
    short_description = "Disallow duplicate class members.",
);

impl Rule for NoDupeClassMembers {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::ClassBody(body) = node.kind() else { return };
        check_duplicate_members(body, ctx, |element| {
            element.property_key().is_some_and(PropertyKey::is_computed)
        });
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoDupeClassMembers>();
}
