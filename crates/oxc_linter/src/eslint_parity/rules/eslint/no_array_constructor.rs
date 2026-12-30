use oxc_ast::{
    AstKind,
    ast::{Argument, Expression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        automatic_semicolons::{is_start_of_expression_statement, needs_preceding_semicolon},
        typescript_extends::array_constructor_arguments,
        variables::{is_known_global, scope_of},
    },
    fixer::RuleFixer,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoArrayConstructor;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows the `Array` constructor where an array literal does the same.
    ///
    /// ### Why is this bad?
    ///
    /// `Array(3)` makes three holes, `Array(3, 1)` makes two elements. A literal is never
    /// surprising.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// new Array(0, 1, 2);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// [0, 1, 2];
    /// Array(length);
    /// ```
    NoArrayConstructor,
    eslint,
    pedantic,
    tokens,
    fix = fix_suggestion,
    version = "1.100.0",
    short_description = "Disallow `Array` constructors.",
);

impl Rule for NoArrayConstructor {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let (callee, arguments, has_types, is_optional, span) = match node.kind() {
            AstKind::CallExpression(call) => (
                &call.callee,
                &call.arguments,
                call.type_arguments.is_some(),
                call.optional,
                call.span,
            ),
            AstKind::NewExpression(expression) => (
                &expression.callee,
                &expression.arguments,
                expression.type_arguments.is_some(),
                false,
                expression.span,
            ),
            _ => return,
        };
        let Expression::Identifier(id) = callee.without_parentheses() else { return };
        if id.name != "Array"
            || has_types
            || matches!(arguments.as_slice(), [only] if !only.is_spread())
        {
            return;
        }
        // `Array` must be the built-in one, which the code does not declare
        if !is_known_global("Array", scope_of(node.id(), ctx), ctx) {
            return;
        }

        let source_code = ctx.source_code();
        let inside = array_constructor_arguments(span, callee.span().end, ctx);
        let arguments_text = inside.map_or("", |inside| ctx.source_range(inside));
        // Comments between the start and the `(`, or the end of the callee without one
        let comments_end = inside.map_or(span.end, |inside| inside.start - 1);
        let has_comments = source_code.comments_exist_between(span.start, comments_end);
        let spreads = arguments
            .iter()
            .filter(|argument| matches!(argument, Argument::SpreadElement(_)))
            .count();
        let is_unsafe =
            is_optional || (!arguments.is_empty() && arguments.len() - spreads < 2) || has_comments;
        let needs_semicolon =
            is_start_of_expression_statement(node, ctx) && needs_preceding_semicolon(span, ctx);
        let (replacement, message) = if needs_semicolon {
            (
                format!(";[{arguments_text}]"),
                "Replace with an array literal, add preceding semicolon.",
            )
        } else {
            (format!("[{arguments_text}]"), "Replace with an array literal.")
        };
        let diagnostic =
            OxcDiagnostic::warn("The array literal notation [] is preferable.").with_label(span);
        if is_unsafe {
            let fixer = RuleFixer::new(FixKind::Suggestion, ctx);
            ctx.diagnostic_with_suggestions(
                diagnostic,
                [fixer.replace(span, replacement).with_message(message)],
            );
        } else {
            ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(span, replacement));
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoArrayConstructor>();
}
