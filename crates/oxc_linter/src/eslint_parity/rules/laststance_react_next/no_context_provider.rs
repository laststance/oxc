use oxc_ast::{AstKind, ast::JSXElementName};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        eslint_react::is_component_name, laststance_react_next::is_react_19_or_later,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoContextProvider;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `<SomethingContext.Provider>`. It only runs if `settings['react-x'].version`
    /// is 19 or later, which is the default.
    ///
    /// ### Why is this bad?
    ///
    /// React 19 renders the context itself as the provider, so `.Provider` is noise.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <ThemeContext.Provider value={theme}>{children}</ThemeContext.Provider>
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <ThemeContext value={theme}>{children}</ThemeContext>
    /// ```
    NoContextProvider,
    laststance_react_next,
    style,
    fix = fix,
    version = "1.100.0",
    short_description = "Disallow `<Context.Provider>` in favor of `<Context>`.",
);

impl Rule for NoContextProvider {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXElement(element) = node.kind() else { return };
        let opening = &element.opening_element;
        let JSXElementName::MemberExpression(member) = &opening.name else { return };
        if member.property.name != "Provider" {
            return;
        }
        let context = member.object.to_string();
        let own_name = context.rsplit('.').next().unwrap_or_default();
        if !own_name.ends_with("Context") || !is_component_name(own_name) {
            return;
        }
        // The original skips files that never spell the name, even if a `\u` escape does
        if !ctx.source_text().contains("Provider") || !is_react_19_or_later(ctx) {
            return;
        }
        let diagnostic = OxcDiagnostic::warn(
            "In React 19, you can render '<Context>' as a provider instead of '<Context.Provider>'.",
        )
        .with_label(element.span);
        ctx.diagnostic_with_fix(diagnostic, |fixer| {
            let start = opening.name.span();
            // One edit covers both names, so the text between them stays
            match &element.closing_element {
                Some(closing) => {
                    let between = Span::new(start.end, closing.name.span().start);
                    let text = format!("{context}{}{context}", ctx.source_range(between));
                    fixer.replace(start.merge(closing.name.span()), text)
                }
                None => fixer.replace(start, context.clone()),
            }
        });
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoContextProvider>();
}
