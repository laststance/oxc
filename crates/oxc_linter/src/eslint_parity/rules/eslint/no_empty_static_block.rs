use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct NoEmptyStaticBlock;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows empty `static` blocks without a comment.
    ///
    /// ### Why is this bad?
    ///
    /// An empty block does nothing. It is often what is left of a refactoring.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// class Foo { static {} }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// class Foo { static { /* empty */ } }
    /// ```
    NoEmptyStaticBlock,
    eslint,
    correctness,
    tokens,
    suggestion,
    version = "1.100.0",
    short_description = "Disallow empty static blocks.",
);

impl Rule for NoEmptyStaticBlock {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::StaticBlock(block) = node.kind() else { return };
        if !block.body.is_empty() {
            return;
        }
        let source_code = ctx.source_code();
        let tokens = source_code.tokens_in(block.span);
        // The original takes the second token for the brace, which is `static` behind a modifier
        let (Some(opening), Some([brace, _])) = (tokens.get(1), tokens.last_chunk::<2>()) else {
            return;
        };
        if source_code.comments_exist_between(brace.end(), block.span.end) {
            return;
        }
        // Between the braces
        let inside = Span::new(opening.end(), block.span.end - 1);
        ctx.diagnostic_with_suggestion(
            OxcDiagnostic::warn("Unexpected empty static block.")
                .with_label(Span::new(opening.start(), block.span.end)),
            |fixer| {
                fixer
                    .replace(inside, " /* empty */ ")
                    .with_message("Add comment inside empty static block.")
            },
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoEmptyStaticBlock>();
}
