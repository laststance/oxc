use oxc_ast::{
    AstKind,
    ast::{JSXAttributeItem, JSXAttributeValue, JSXElement, JSXExpression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{
        source_code::is_whitespace,
        utils::{
            eslint_react_jsx::{create_element_prop, find_attribute, is_meaningful_child},
            js_text::jsx_attribute_text,
        },
    },
    fixer::{RuleFix, RuleFixer},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct JsxNoChildrenProp;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows passing `children` as a prop.
    ///
    /// ### Why is this bad?
    ///
    /// Content between the tags says the same thing and reads as the tree it renders.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <Card children="Title" />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <Card>Title</Card>
    /// ```
    JsxNoChildrenProp,
    eslint_react,
    style,
    suggestion,
    version = "1.100.0",
    short_description = "Disallow passing `children` as a prop.",
);

/// The one report of this rule. `run` uses it for `createElement` and for JSX.
fn message() -> OxcDiagnostic {
    OxcDiagnostic::warn("Do not pass 'children' as props.")
}

/// The source for the content that replaces a `children` attribute.
fn children_text(ctx: &LintContext, value: Option<&JSXAttributeValue>) -> Option<String> {
    match value? {
        JSXAttributeValue::StringLiteral(literal) => {
            let mut text = String::new();
            for char in jsx_attribute_text(literal, ctx).chars() {
                match char {
                    '&' => text.push_str("&amp;"),
                    '<' => text.push_str("&lt;"),
                    '>' => text.push_str("&gt;"),
                    '{' => text.push_str("&#123;"),
                    '}' => text.push_str("&#125;"),
                    char => text.push(char),
                }
            }
            Some(text)
        }
        JSXAttributeValue::ExpressionContainer(container) => {
            if matches!(container.expression, JSXExpression::EmptyExpression(_)) {
                return None;
            }
            let expression = container.expression.to_expression().without_parentheses();
            let text = ctx.source_range(expression.span());
            // An element can stand between the tags as it is
            Some(if expression.is_jsx() { text.to_string() } else { format!("{{{text}}}") })
        }
        JSXAttributeValue::Element(_) | JSXAttributeValue::Fragment(_) => None,
    }
}

/// Removes an attribute together with the whitespace before it.
fn remove_attribute(ctx: &LintContext, fixer: RuleFixer<'_, '_>, attribute: Span) -> RuleFix {
    let before = ctx.source_text()[..attribute.start as usize].trim_end_matches(is_whitespace);
    #[expect(clippy::cast_possible_truncation, reason = "files are under 4 GiB")]
    let start = before.len() as u32;
    fixer.delete_range(Span::new(start, attribute.end))
}

/// The suggestion that moves the value of the attribute between the tags.
///
/// @returns `None` for a self-closing tag that ends with `/ >`. The original looks for `/>` and stops ESLint with an
/// error there.
fn move_to_content(
    ctx: &LintContext,
    element: &JSXElement,
    attribute: Span,
    children: String,
) -> Option<RuleFix> {
    let fixer = RuleFixer::new(FixKind::Suggestion, ctx).for_multifix();
    let opening = &element.opening_element;
    let mut fix = fixer.new_fix_with_capacity(2);
    fix.push(remove_attribute(ctx, fixer, attribute));
    if let Some(closing) = &element.closing_element {
        fix.push(fixer.insert_text_before_range(closing.span, children));
    } else {
        // Open the self-closing tag
        let tag = ctx.source_range(opening.name.span());
        let rest = ctx.source_range(Span::new(attribute.end, opening.span.end));
        let between = rest[..rest.rfind("/>")?].trim_end_matches(is_whitespace);
        #[expect(clippy::cast_possible_truncation, reason = "files are under 4 GiB")]
        let start = attribute.end + between.len() as u32;
        fix.push(fixer.replace(Span::new(start, opening.span.end), format!(">{children}</{tag}>")));
    }
    Some(fix.with_message("Move 'children' to element content."))
}

impl Rule for JsxNoChildrenProp {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::CallExpression(call) => {
                // Extra arguments are the business of `no-children-prop-with-children`
                if let Some(span) = create_element_prop(call, "children", ctx)
                    && call.arguments.len() <= 2
                {
                    ctx.diagnostic(message().with_label(span));
                }
            }
            AstKind::JSXElement(element) => {
                let Some(prop) = find_attribute(element, "children") else { return };
                if element.children.iter().any(is_meaningful_child) {
                    return;
                }
                // A later spread could override the moved content
                let has_later_spread = element.opening_element.attributes.iter().any(|item| {
                    matches!(item, JSXAttributeItem::SpreadAttribute(spread)
                        if spread.span.start > prop.span.start)
                });
                let diagnostic = message().with_label(prop.span);
                let suggestion = children_text(ctx, prop.value.as_ref())
                    .filter(|_| !has_later_spread)
                    .and_then(|children| move_to_content(ctx, element, prop.span, children));
                match suggestion {
                    Some(fix) => ctx.diagnostic_with_suggestions(diagnostic, [fix]),
                    None => ctx.diagnostic(diagnostic),
                }
            }
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxNoChildrenProp>();
}
