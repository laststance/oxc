use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct NoJsxWithoutReturn;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows JSX that is a statement of its own, so it is neither returned nor assigned.
    ///
    /// ### Why is this bad?
    ///
    /// The element is created and thrown away. A `return` is usually missing.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function App({ ready }) {
    ///   if (!ready) <Spinner />;
    ///   return <Page />;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function App({ ready }) {
    ///   if (!ready) return <Spinner />;
    ///   return <Page />;
    /// }
    /// ```
    NoJsxWithoutReturn,
    laststance_react_next,
    correctness,
    version = "1.100.0",
    short_description = "Disallow JSX elements that are not returned or assigned.",
);

impl Rule for NoJsxWithoutReturn {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::ExpressionStatement(statement) = node.kind() else { return };
        if !matches!(
            statement.expression.without_parentheses(),
            Expression::JSXElement(_) | Expression::JSXFragment(_)
        ) {
            return;
        }
        // An `if` branch without braces gets its own message, and only that one
        let message = match ctx.nodes().parent_kind(node.id()) {
            AstKind::IfStatement(parent) if parent.consequent.span() == statement.span => {
                "JSX in if statement must be returned or wrapped in a block. Did you forget to write \"return\" or \"{}\"?"
            }
            AstKind::IfStatement(_) => {
                "JSX in else statement must be returned or wrapped in a block. Did you forget to write \"return\" or \"{}\"?"
            }
            _ => "JSX must be returned or assigned. Did you forget to write \"return\"?",
        };
        ctx.diagnostic(OxcDiagnostic::warn(message).with_label(statement.span));
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoJsxWithoutReturn>();
}
