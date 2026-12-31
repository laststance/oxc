use oxc_ast::{
    AstKind,
    ast::{BindingPattern, Statement},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode, context::LintContext, eslint_parity::utils::estree_nodes::identifier_name, rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUselessCatch;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports a `catch` clause that only throws the same error again.
    ///
    /// ### Why is this bad?
    ///
    /// The code does the same without it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// try {
    ///   save();
    /// } catch (error) {
    ///   throw error;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// try {
    ///   save();
    /// } catch (error) {
    ///   log(error);
    ///   throw error;
    /// }
    /// ```
    NoUselessCatch,
    eslint,
    correctness,
    version = "1.100.0",
    short_description = "Disallow unnecessary `catch` clauses.",
);

impl Rule for NoUselessCatch {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::TryStatement(statement) = node.kind() else { return };
        let Some(clause) = &statement.handler else { return };
        let Some(BindingPattern::BindingIdentifier(id)) =
            clause.param.as_ref().map(|param| &param.pattern)
        else {
            return;
        };
        // Code after the `throw` never runs, so only the first statement counts
        let Some(Statement::ThrowStatement(throw)) = clause.body.body.first() else { return };
        if identifier_name(&throw.argument) != Some(id.name.as_str()) {
            return;
        }
        let (message, span) = if statement.finalizer.is_some() {
            ("Unnecessary catch clause.", clause.span)
        } else {
            ("Unnecessary try/catch wrapper.", statement.span)
        };
        ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUselessCatch>();
}
