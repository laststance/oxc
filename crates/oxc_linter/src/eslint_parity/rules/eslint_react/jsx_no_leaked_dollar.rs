use oxc_ast::{AstKind, ast::JSXChild};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{
        source_code::is_whitespace,
        utils::{eslint_react_dom::is_meaningful_child, js_text::jsx_child_text},
    },
    fixer::RuleFixer,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct JsxNoLeakedDollar;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a `$` before `{value}` in JSX.
    ///
    /// ### Why is this bad?
    ///
    /// It usually comes from pasting a template string, and the `$` shows up on screen.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <p>Hello ${name}</p>
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <p>Hello {name}</p>
    /// ```
    JsxNoLeakedDollar,
    eslint_react,
    suspicious,
    suggestion,
    version = "1.100.0",
    short_description = "Disallow a leaked `$` in JSX.",
);

impl Rule for JsxNoLeakedDollar {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let children = match node.kind() {
            AstKind::JSXElement(element) => &element.children,
            AstKind::JSXFragment(fragment) => &fragment.children,
            _ => return,
        };
        for pair in children.windows(2) {
            let [JSXChild::Text(text), next @ JSXChild::ExpressionContainer(_)] = pair else {
                continue;
            };
            let value = jsx_child_text(text, ctx);
            // `$` in the source, not an entity for it
            if !value.ends_with('$') || !ctx.source_range(text.span).ends_with('$') {
                continue;
            }
            // A lone `$` before one value is a price
            let meaningful = children.iter().filter(|child| is_meaningful_child(child)).count();
            if value.trim_matches(is_whitespace) == "$"
                && meaningful == 1 + usize::from(is_meaningful_child(next))
            {
                continue;
            }
            let dollar = Span::new(text.span.end - 1, text.span.end);
            let fixer = RuleFixer::new(FixKind::Suggestion, ctx);
            ctx.diagnostic_with_suggestions(
                OxcDiagnostic::warn("Leaked '$' in JSX. This '$' will be rendered as text nodes.")
                    .with_label(dollar),
                [fixer.delete_range(dollar).with_message("Remove the text node '$'.")],
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxNoLeakedDollar>();
}
