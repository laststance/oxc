use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    AstNode, context::LintContext, eslint_parity::utils::ast_utils::equal_tokens, rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoDuplicateCase;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows two `case` clauses with the same test.
    ///
    /// ### Why is this bad?
    ///
    /// Only the first one can ever run.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// switch (a) {
    ///   case 1: break;
    ///   case 1: break;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// switch (a) {
    ///   case 1: break;
    ///   case 2: break;
    /// }
    /// ```
    NoDuplicateCase,
    eslint,
    correctness,
    tokens,
    version = "1.100.0",
    short_description = "Disallow duplicate case labels.",
);

impl Rule for NoDuplicateCase {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::SwitchStatement(statement) = node.kind() else { return };
        if statement.cases.len() < 2 {
            return;
        }
        let source_code = ctx.source_code();
        let is_typescript = ctx.source_type().is_typescript();
        let mut previous = vec![];
        for case in &statement.cases {
            let Some(test) = &case.test else { continue };
            let test = test.without_parentheses().span();
            if previous.iter().any(|other| equal_tokens(&source_code, *other, test, is_typescript))
            {
                ctx.diagnostic(OxcDiagnostic::warn("Duplicate case label.").with_label(case.span));
            } else {
                previous.push(test);
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoDuplicateCase>();
}
