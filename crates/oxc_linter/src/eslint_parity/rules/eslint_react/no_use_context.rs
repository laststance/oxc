use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    AstNode,
    context::{ContextHost, LintContext},
    eslint_parity::utils::eslint_react::{Settings, expression_kind, is_api_call},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUseContext;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Prefers `use` over `useContext`. The rule needs React 19 or later.
    ///
    /// ### Why is this bad?
    ///
    /// `use` reads a context like `useContext` does, but it also works after an early `return` and
    /// inside an `if`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// import { useContext } from "react";
    ///
    /// function Button() {
    ///   const theme = useContext(ThemeContext);
    ///   return <button className={theme} />;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// import { use } from "react";
    ///
    /// function Button() {
    ///   const theme = use(ThemeContext);
    ///   return <button className={theme} />;
    /// }
    /// ```
    NoUseContext,
    eslint_react,
    style,
    suggestion,
    alias = "x-no-use-context",
    version = "1.100.0",
    short_description = "Prefer `use` over `useContext`.",
);

impl Rule for NoUseContext {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::CallExpression(call) = node.kind() else { return };
        if !is_api_call(node.kind(), "useContext", ctx)
            || Settings::from_context(ctx).is_react_below(19)
        {
            return;
        }
        let callee = expression_kind(&call.callee);
        let diagnostic = OxcDiagnostic::warn(
            "In React 19, 'use' is preferred over 'useContext' because it is more flexible.",
        )
        .with_label(callee.span());
        let name = match callee {
            AstKind::IdentifierReference(it) => it.span,
            AstKind::StaticMemberExpression(it) => it.property.span,
            // A type assertion around the callee gets no suggestion
            _ => {
                ctx.diagnostic(diagnostic);
                return;
            }
        };
        ctx.diagnostic_with_suggestion(diagnostic, |fixer| {
            fixer.replace(name, "use").with_message("Replace 'useContext' with 'use'.")
        });
    }

    fn should_run(&self, ctx: &ContextHost) -> bool {
        ctx.source_text().contains("useContext")
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUseContext>();
}
