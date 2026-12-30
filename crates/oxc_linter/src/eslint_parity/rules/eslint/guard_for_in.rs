use oxc_ast::{AstKind, ast::Statement};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct GuardForIn;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires the body of a `for-in` loop to start with an `if` statement that filters keys.
    ///
    /// ### Why is this bad?
    ///
    /// `for-in` also visits keys from the prototype chain, which is rarely what the loop wants.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// for (key in foo) {
    ///   doSomething(key);
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// for (key in foo) {
    ///   if (Object.hasOwn(foo, key)) {
    ///     doSomething(key);
    ///   }
    /// }
    /// ```
    GuardForIn,
    eslint,
    style,
    version = "1.100.0",
    short_description = "Require `for-in` loops to include an `if` statement.",
);

impl Rule for GuardForIn {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::ForInStatement(statement) = node.kind() else { return };
        let is_guarded = match &statement.body {
            Statement::EmptyStatement(_) | Statement::IfStatement(_) => true,
            Statement::BlockStatement(block) => match block.body.as_slice() {
                [] | [Statement::IfStatement(_)] => true,
                // Other statements may follow an `if` that only skips the key
                [Statement::IfStatement(first), ..] => match &first.consequent {
                    Statement::ContinueStatement(_) => true,
                    Statement::BlockStatement(consequent) => {
                        matches!(consequent.body.as_slice(), [Statement::ContinueStatement(_)])
                    }
                    _ => false,
                },
                _ => false,
            },
            _ => false,
        };
        if !is_guarded {
            ctx.diagnostic(
                OxcDiagnostic::warn(
                    "The body of a for-in should be wrapped in an if statement to filter unwanted \
                     properties from the prototype.",
                )
                .with_label(statement.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<GuardForIn>();
}
