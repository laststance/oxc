use oxc_ast::{AstKind, ast::Statement};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct NoCaseDeclarations;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `let`, `const`, `function` and `class` declarations right inside `case` and
    /// `default` clauses.
    ///
    /// ### Why is this bad?
    ///
    /// The name is visible in the whole `switch`, but only gets a value when its clause runs.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// switch (foo) {
    ///   case 1:
    ///     let x = 1;
    ///     break;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// switch (foo) {
    ///   case 1: {
    ///     let x = 1;
    ///     break;
    ///   }
    /// }
    /// ```
    NoCaseDeclarations,
    eslint,
    pedantic,
    suggestion,
    version = "1.100.0",
    short_description = "Disallow lexical declarations in `case` clauses.",
);

fn is_lexical_declaration(statement: &Statement) -> bool {
    match statement {
        // An overload without a body is another node in ESTree
        Statement::FunctionDeclaration(function) => function.body.is_some(),
        Statement::ClassDeclaration(_) => true,
        Statement::VariableDeclaration(declaration) => !declaration.kind.is_var(),
        _ => false,
    }
}

impl Rule for NoCaseDeclarations {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::SwitchCase(case) = node.kind() else { return };
        let (Some(first), Some(last)) = (case.consequent.first(), case.consequent.last()) else {
            return;
        };
        for statement in &case.consequent {
            if !is_lexical_declaration(statement) {
                continue;
            }
            ctx.diagnostic_with_suggestion(
                OxcDiagnostic::warn("Unexpected lexical declaration in case block.")
                    .with_label(statement.span()),
                |fixer| {
                    let fixer = fixer.for_multifix();
                    let mut fix = fixer.new_fix_with_capacity(2);
                    fix.push(fixer.insert_text_before_range(first.span(), "{ "));
                    fix.push(fixer.insert_text_after_range(
                        Span::new(first.span().start, last.span().end),
                        " }",
                    ));
                    fix.with_message("Add {} brackets around the case block.")
                },
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoCaseDeclarations>();
}
