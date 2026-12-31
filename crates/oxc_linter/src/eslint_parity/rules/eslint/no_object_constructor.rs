use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::automatic_semicolons::{
        is_start_of_expression_statement, needs_preceding_semicolon,
    },
    fixer::RuleFixer,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoObjectConstructor;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `Object()` and `new Object()` without an argument.
    ///
    /// ### Why is this bad?
    ///
    /// `{}` does the same and is shorter.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const object = new Object();
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const object = {};
    /// ```
    NoObjectConstructor,
    eslint,
    pedantic,
    tokens,
    suggestion,
    version = "1.100.0",
    short_description = "Disallow calls to the `Object` constructor without an argument.",
);

impl Rule for NoObjectConstructor {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let (callee, arguments, span) = match node.kind() {
            AstKind::CallExpression(call) => (&call.callee, &call.arguments, call.span),
            AstKind::NewExpression(expression) => {
                (&expression.callee, &expression.arguments, expression.span)
            }
            _ => return,
        };
        let Expression::Identifier(id) = callee.without_parentheses() else { return };
        if id.name != "Object" || !arguments.is_empty() {
            return;
        }
        let scopes = ctx.scope_manager();
        // `Object` must be the built-in one, which the code does not declare
        if !scopes
            .variable_by_name(scopes.scope_of(node.id(), ctx), "Object")
            .is_some_and(|variable| scopes.variables[variable].identifiers.is_empty())
        {
            return;
        }
        // A `{` at the start of a statement or of an arrow body opens a block
        let needs_parentheses = is_start_of_expression_statement(node, ctx)
            || ctx
                .source_code()
                .token_before(span.start)
                .is_some_and(|token| token.kind() == Kind::Arrow);
        let (replacement, message) = if !needs_parentheses {
            ("{}", "Replace with '{}'.")
        } else if needs_preceding_semicolon(span, ctx) {
            (";({})", "Replace with '({})', add preceding semicolon.")
        } else {
            ("({})", "Replace with '({})'.")
        };
        let fixer = RuleFixer::new(FixKind::Suggestion, ctx);
        ctx.diagnostic_with_suggestions(
            OxcDiagnostic::warn("The object literal notation {} is preferable.").with_label(span),
            [fixer.replace(span, replacement).with_message(message)],
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoObjectConstructor>();
}
