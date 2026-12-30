use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct NoExtraLabel;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a label on `break` or `continue` that would reach the same statement without it.
    ///
    /// ### Why is this bad?
    ///
    /// The label makes the reader look for a jump that is not there.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// A: while (a) { break A; }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// A: while (a) { while (b) { break A; } }
    /// ```
    NoExtraLabel,
    eslint,
    style,
    tokens,
    fix,
    version = "1.100.0",
    short_description = "Disallow unnecessary labels.",
);

/// Loops and `switch`, which a `break` without a label leaves.
fn is_breakable(kind: AstKind) -> bool {
    matches!(
        kind,
        AstKind::WhileStatement(_)
            | AstKind::DoWhileStatement(_)
            | AstKind::ForStatement(_)
            | AstKind::ForInStatement(_)
            | AstKind::ForOfStatement(_)
            | AstKind::SwitchStatement(_)
    )
}

impl Rule for NoExtraLabel {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let label = match node.kind() {
            AstKind::BreakStatement(statement) => statement.label.as_ref(),
            AstKind::ContinueStatement(statement) => statement.label.as_ref(),
            _ => return,
        };
        let Some(label) = label else { return };

        // The closest statement that either has this label or could be left without one
        let mut ancestors = ctx.nodes().ancestor_kinds(node.id()).peekable();
        while let Some(kind) = ancestors.next() {
            if is_breakable(kind) {
                if matches!(
                    ancestors.peek(),
                    Some(AstKind::LabeledStatement(around)) if around.label.name == label.name
                ) {
                    break;
                }
                return;
            }
            // The label of a loop or `switch` was looked at with its body
            if let AstKind::LabeledStatement(statement) = kind
                && statement.label.name == label.name
            {
                return;
            }
        }
        if ancestors.peek().is_none() {
            return;
        }

        let span: Span = label.span;
        let diagnostic =
            OxcDiagnostic::warn(format!("This label '{}' is unnecessary.", label.name))
                .with_label(span);
        let source_code = ctx.source_code();
        match source_code.first_token(node.span()) {
            Some(keyword) if !source_code.comments_exist_between(keyword.end(), span.start) => {
                let removed = Span::new(keyword.end(), span.end);
                ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.delete_range(removed));
            }
            _ => ctx.diagnostic(diagnostic),
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoExtraLabel>();
}
