use oxc_ast::{
    AstKind,
    ast::{JSXAttributeItem, JSXElementName},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode, context::LintContext, eslint_parity::SourceCode,
    eslint_parity::utils::react_jsx::attribute_name_data, rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct JsxPropsNoMultiSpaces;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows more than one space, or an empty line, between the props of a JSX tag.
    ///
    /// ### Why is this bad?
    ///
    /// Extra space between props looks like a typo and breaks the list apart.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```jsx
    /// <App   spacey="true" />;
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <App spacey="true" />;
    /// ```
    JsxPropsNoMultiSpaces,
    react,
    style,
    tokens,
    fix = fix,
    version = "1.100.0",
    short_description = "Disallow multiple spaces between inline JSX props.",
);

/// The tag name or a prop, with the range and lines that the original reads from it.
struct Part {
    /// End of `range`, where the gap to the next part starts.
    range_end: u32,
    /// End of `loc`.
    loc_end: u32,
    name: String,
}

/// The name that a message gives the tag name, which the original reads as a prop.
fn tag_name(name: &JSXElementName) -> String {
    match name {
        // The original takes `name.name` of `a:b`, which is `b`
        JSXElementName::NamespacedName(name) => name.name.name.to_string(),
        name => name.to_string(),
    }
}

/// The part for one prop. The rule calls it for every prop of a tag.
fn prop_part(item: &JSXAttributeItem, source_code: &SourceCode) -> Part {
    let name = match item {
        JSXAttributeItem::Attribute(attribute) => attribute_name_data(&attribute.name).to_string(),
        JSXAttributeItem::SpreadAttribute(spread) => {
            source_code.text_of(spread.argument.without_parentheses().span()).to_string()
        }
    };
    let end = item.span().end;
    Part { range_end: end, loc_end: end, name }
}

impl Rule for JsxPropsNoMultiSpaces {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        if element.attributes.is_empty() {
            return;
        }
        let source_code = ctx.source_code();
        let name_end = element.name.span().end;
        // With type arguments the original keeps the lines of the whole opening tag
        let mut previous = match &element.type_arguments {
            Some(arguments) => Part {
                range_end: arguments.span.end,
                loc_end: element.span.end,
                name: tag_name(&element.name),
            },
            None => Part { range_end: name_end, loc_end: name_end, name: tag_name(&element.name) },
        };

        for item in &element.attributes {
            let span = item.span();
            let part = prop_part(item, &source_code);
            let message = |text: &str| {
                OxcDiagnostic::warn(format!("{text} “{}” and “{}”", previous.name, part.name))
                    .with_label(span)
            };

            // A line gap counts before the first comment, between two comments and after the last
            let mut end = previous.loc_end;
            let has_empty_line = source_code
                .comments_before(span.start)
                .iter()
                .map(|comment| comment.span)
                .chain([span])
                .any(|next| {
                    let gap = next.start > end
                        && source_code.line_of(next.start) - source_code.line_of(end) >= 2;
                    end = next.end;
                    gap
                });
            if has_empty_line {
                ctx.diagnostic(message("Expected no line gap between"));
            }

            if source_code.is_same_line(previous.loc_end, span.end) {
                let gap = Span::new(previous.range_end, span.start);
                if source_code.text_of(gap) != " " {
                    ctx.diagnostic_with_fix(message("Expected only one space between"), |fixer| {
                        fixer.replace(gap, " ")
                    });
                }
            }
            previous = part;
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxPropsNoMultiSpaces>();
}
