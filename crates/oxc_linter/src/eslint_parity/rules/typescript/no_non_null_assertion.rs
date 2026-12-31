use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::GetSpan;
use oxc_syntax::operator::UnaryOperator;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{estree_nodes, typescript::is_assignee},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoNonNullAssertion;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows non-null assertions with the `!` postfix operator.
    ///
    /// ### Why is this bad?
    ///
    /// The `!` is gone after compiling, so nothing checks the value.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// const x = foo!.bar;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// const x = foo?.bar;
    /// ```
    NoNonNullAssertion,
    typescript,
    restriction,
    tokens,
    suggestion,
    version = "1.100.0",
    short_description = "Disallow non-null assertions using the `!` postfix operator.",
);

impl Rule for NoNonNullAssertion {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::TSNonNullExpression(assertion) = node.kind() else { return };
        let diagnostic =
            OxcDiagnostic::warn("Forbidden non-null assertion.").with_label(assertion.span);
        let source_code = ctx.source_code();
        let Some(mark) = source_code.token_after_of(assertion.expression.span().end, Kind::Bang)
        else {
            return;
        };
        let mark = mark.span();
        let parent = estree_nodes::parent(node.id(), ctx);
        // Whether the assertion is what a member is read from, or what is called
        let is_this =
            |expression: &Expression| expression.without_parentheses().span() == assertion.span;
        let change = match parent.kind() {
            AstKind::StaticMemberExpression(member) if is_this(&member.object) => {
                for_member(member.optional, false, parent, ctx)
            }
            AstKind::PrivateFieldExpression(member) if is_this(&member.object) => {
                for_member(member.optional, false, parent, ctx)
            }
            AstKind::ComputedMemberExpression(member) if is_this(&member.object) => {
                for_member(member.optional, true, parent, ctx)
            }
            AstKind::CallExpression(call) if is_this(&call.callee) => {
                Some(if call.optional { Change::Remove } else { Change::Replace })
            }
            _ => None,
        };
        let Some(change) = change else {
            ctx.diagnostic(diagnostic);
            return;
        };
        ctx.diagnostic_with_suggestion(diagnostic, |fixer| {
            let fix = match change {
                Change::Remove => fixer.delete_range(mark),
                Change::Replace => fixer.replace(mark, "?."),
                Change::MoveToDot => {
                    let mut fix = fixer.new_fix_with_capacity(2);
                    fix.push(fixer.delete_range(mark));
                    if let Some(dot) = source_code.token_after(mark.end) {
                        fix.push(fixer.insert_text_before(&dot.span(), "?"));
                    }
                    fix
                }
            };
            fix.with_message(
                "Consider using the optional chain operator `?.` instead. This operator includes runtime checks, so it is safer than the compile-only non-null assertion operator.",
            )
        });
    }
}

/// How the suggestion gets rid of a `!`.
#[derive(Clone, Copy)]
enum Change {
    /// The access is already optional, so the `!` only goes away.
    Remove,
    /// `!` becomes `?.`.
    Replace,
    /// `!.` becomes `?.`.
    MoveToDot,
}

/// Suggestion for a `!` in front of a member access, if the original has one.
fn for_member(
    optional: bool,
    computed: bool,
    member: &AstNode,
    ctx: &LintContext,
) -> Option<Change> {
    // `a!.b = c` cannot become `a?.b = c`
    if is_assignee(member.id(), ctx) && !is_delete_operand(member, ctx) {
        return None;
    }
    Some(match (optional, computed) {
        (true, _) => Change::Remove,
        (false, true) => Change::Replace,
        (false, false) => Change::MoveToDot,
    })
}

/// Whether `delete` removes this member, also through an optional chain.
fn is_delete_operand(member: &AstNode, ctx: &LintContext) -> bool {
    let parent = estree_nodes::parent(member.id(), ctx);
    match parent.kind() {
        AstKind::ChainExpression(_) => is_delete_operand(parent, ctx),
        AstKind::UnaryExpression(unary) => unary.operator == UnaryOperator::Delete,
        _ => false,
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoNonNullAssertion>();
}
