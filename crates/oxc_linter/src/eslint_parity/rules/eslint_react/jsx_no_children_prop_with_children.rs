use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{
        source_code::is_whitespace,
        utils::eslint_react_dom::{create_element_prop, find_attribute, is_meaningful_child},
    },
    fixer::RuleFixer,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct JsxNoChildrenPropWithChildren;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a `children` prop on an element that also has content.
    ///
    /// ### Why is this bad?
    ///
    /// The content wins, so the prop is silently lost.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <Card children="Title">Body</Card>
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <Card>Body</Card>
    /// ```
    JsxNoChildrenPropWithChildren,
    eslint_react,
    correctness,
    suggestion,
    version = "1.100.0",
    short_description = "Disallow a `children` prop together with content.",
);

/// The one report of this rule. `run` uses it for `createElement` and for JSX.
fn message() -> OxcDiagnostic {
    OxcDiagnostic::warn(
        "Do not pass 'children' as a prop when the element already has children content.",
    )
}

impl Rule for JsxNoChildrenPropWithChildren {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::CallExpression(call) => {
                if let Some(span) = create_element_prop(ctx, call, "children")
                    && call.arguments.len() > 2
                {
                    ctx.diagnostic(message().with_label(span));
                }
            }
            AstKind::JSXElement(element) => {
                let Some(prop) = find_attribute(element, "children") else { return };
                if !element.children.iter().any(is_meaningful_child) {
                    return;
                }
                let fixer = RuleFixer::new(FixKind::Suggestion, ctx);
                // The attribute goes with the whitespace before it
                let before = &ctx.source_text()[..prop.span.start as usize];
                #[expect(clippy::cast_possible_truncation, reason = "files are under 4 GiB")]
                let start = before.trim_end_matches(is_whitespace).len() as u32;
                let mut suggestions = vec![
                    fixer
                        .delete_range(Span::new(start, prop.span.end))
                        .with_message("Remove the 'children' prop."),
                ];
                if let (Some(first), Some(last)) =
                    (element.children.first(), element.children.last())
                {
                    suggestions.push(
                        fixer
                            .delete_range(Span::new(first.span().start, last.span().end))
                            .with_message("Remove the nested children content."),
                    );
                }
                ctx.diagnostic_with_suggestions(message().with_label(prop.span), suggestions);
            }
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxNoChildrenPropWithChildren>();
}
