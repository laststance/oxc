use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    AstNode,
    context::{ContextHost, LintContext},
    eslint_parity::utils::eslint_react::{Settings, element_name, is_component_name},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoContextProvider;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Prefers `<Context>` over `<Context.Provider>`. The rule needs React 19 or later.
    ///
    /// ### Why is this bad?
    ///
    /// React 19 renders a context itself as a provider. `<Context.Provider>` is longer and will be
    /// deprecated.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function App({ children }) {
    ///   return <ThemeContext.Provider value="dark">{children}</ThemeContext.Provider>;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function App({ children }) {
    ///   return <ThemeContext value="dark">{children}</ThemeContext>;
    /// }
    /// ```
    NoContextProvider,
    eslint_react,
    style,
    suggestion,
    alias = "x-no-context-provider",
    version = "1.100.0",
    short_description = "Prefer `<Context>` over `<Context.Provider>`.",
);

impl Rule for NoContextProvider {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXElement(element) = node.kind() else { return };
        let full_name = element_name(&element.opening_element);
        let Some(context_name) = full_name.strip_suffix(".Provider") else { return };
        let context_self_name = context_name.rsplit('.').next().unwrap_or_default();
        if !context_self_name.ends_with("Context") || Settings::from_context(ctx).is_react_below(19)
        {
            return;
        }
        let diagnostic = OxcDiagnostic::warn("In React 19, you can render '<Context>' as a provider instead of '<Context.Provider>'.")
            .with_label(element.span);
        // `<themeContext>` would be an HTML element
        if !is_component_name(context_self_name) {
            ctx.diagnostic(diagnostic);
            return;
        }
        ctx.diagnostic_with_suggestion(diagnostic, |fixer| {
            let fixer = fixer.for_multifix();
            let mut fix = fixer.new_fix_with_capacity(2);
            fix.push(fixer.replace(element.opening_element.name.span(), context_name.to_string()));
            if let Some(closing_element) = &element.closing_element {
                fix.push(fixer.replace(closing_element.name.span(), context_name.to_string()));
            }
            fix.with_message("Replace '<Context.Provider>' with '<Context>'.")
        });
    }

    fn should_run(&self, ctx: &ContextHost) -> bool {
        ctx.source_text().contains("Provider")
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoContextProvider>();
}
