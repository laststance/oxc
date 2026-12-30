use oxc_ast::{
    AstKind,
    ast::{ChainElement, Expression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct NoNonNullAssertedOptionalChain;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a non-null assertion after an optional chain.
    ///
    /// ### Why is this bad?
    ///
    /// An optional chain can give `undefined`, so asserting that it does not is wrong.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// foo?.bar!;
    /// foo?.bar()!;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// foo?.bar;
    /// foo?.bar!.baz;
    /// ```
    NoNonNullAssertedOptionalChain,
    typescript,
    correctness,
    suggestion,
    version = "1.100.0",
    short_description = "Disallow non-null assertions after an optional chain expression.",
);

impl Rule for NoNonNullAssertedOptionalChain {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            // `(a?.b)!`
            AstKind::TSNonNullExpression(assertion) => {
                if let Expression::ChainExpression(chain) =
                    assertion.expression.without_parentheses()
                {
                    report(ctx, chain.span, assertion.span);
                }
            }
            // `a?.b!`
            AstKind::ChainExpression(chain) => {
                if let ChainElement::TSNonNullExpression(assertion) = &chain.expression {
                    report(ctx, assertion.span(), assertion.span);
                }
            }
            _ => {}
        }
    }
}

/// @param `span` - What the report covers.
/// @param `assertion` - The assertion whose last character is the `!` to remove.
fn report(ctx: &LintContext, span: Span, assertion: Span) {
    ctx.diagnostic_with_suggestion(
        OxcDiagnostic::warn(
            "Optional chain expressions can return undefined by design - using a non-null assertion is unsafe and wrong.",
        )
        .with_label(span),
        |fixer| {
            fixer
                .delete_range(Span::new(assertion.end - 1, assertion.end))
                .with_message("You should remove the non-null assertion.")
        },
    );
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoNonNullAssertedOptionalChain>();
}
