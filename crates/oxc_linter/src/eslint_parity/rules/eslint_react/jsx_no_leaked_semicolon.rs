use oxc_ast::{AstKind, ast::JSXChild};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{AstNode, context::LintContext, fixer::RuleFixer, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct JsxNoLeakedSemicolon;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a `;` at the start of JSX text.
    ///
    /// ### Why is this bad?
    ///
    /// It usually ends a statement by habit, and the `;` shows up on screen.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <div><Title />;</div>
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <div><Title /></div>
    /// ```
    JsxNoLeakedSemicolon,
    eslint_react,
    suspicious,
    suggestion,
    version = "1.100.0",
    short_description = "Disallow a leaked `;` in JSX.",
);

impl Rule for JsxNoLeakedSemicolon {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let children = match node.kind() {
            AstKind::JSXElement(element) => &element.children,
            AstKind::JSXFragment(fragment) => &fragment.children,
            _ => return,
        };
        for (index, child) in children.iter().enumerate() {
            let JSXChild::Text(text) = child else { continue };
            let raw = ctx.source_range(text.span);
            let after = raw.trim_start_matches(';');
            if after.len() == raw.len() {
                continue;
            }
            let after = after.trim_start_matches([' ', '\t']);
            // `;` that ends the last line, or that ends the content right after a tag or `{}`
            let ends_line = after.starts_with(['\n', '\r']);
            let ends_content = after.is_empty()
                && index + 1 == children.len()
                && matches!(
                    index.checked_sub(1).map(|before| &children[before]),
                    Some(
                        JSXChild::Element(_)
                            | JSXChild::Fragment(_)
                            | JSXChild::ExpressionContainer(_)
                    )
                );
            if !ends_line && !ends_content {
                continue;
            }
            let fixer = RuleFixer::new(FixKind::Suggestion, ctx);
            ctx.diagnostic_with_suggestions(
                OxcDiagnostic::warn("Leaked ';' in JSX. This ';' will be rendered as text nodes.")
                    .with_label(text.span),
                [fixer
                    .delete_range(Span::sized(text.span.start, 1))
                    .with_message("Remove the text node ';'.")],
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxNoLeakedSemicolon>();
}
