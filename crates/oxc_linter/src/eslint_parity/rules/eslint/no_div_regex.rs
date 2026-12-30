use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct NoDivRegex;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a regular expression literal that starts with `=`.
    ///
    /// ### Why is this bad?
    ///
    /// `/=foo/` looks like the start of the `/=` operator.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const pattern = /=foo/;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const pattern = /[=]foo/;
    /// ```
    NoDivRegex,
    eslint,
    restriction,
    fix,
    version = "1.100.0",
    short_description = "Disallow equal signs at the start of regular expressions.",
);

impl Rule for NoDivRegex {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::RegExpLiteral(literal) = node.kind() else { return };
        if ctx.source_range(literal.span).as_bytes().get(1) != Some(&b'=') {
            return;
        }
        let equals = Span::sized(literal.span.start + 1, 1);
        ctx.diagnostic_with_fix(
            OxcDiagnostic::warn("A regular expression literal can be confused with '/='.")
                .with_label(literal.span),
            |fixer| fixer.replace(equals, "[=]"),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoDivRegex>();
}
