//! What the `react/jsx-*` rules share, much of it ports of `eslint-plugin-react/lib/util`.

use oxc_ast::ast::{Expression, JSXAttributeName, JSXExpression};
use oxc_parser::{Kind, Token};
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::{
        SourceCode,
        source_code::{is_line_break, is_whitespace},
    },
};

/// Whether no line break lies between two offsets, as ESLint counts lines.
///
/// Layout rules that need no tokens call it to compare `loc.start.line` and `loc.end.line`.
pub fn is_same_line(ctx: &LintContext, a: u32, b: u32) -> bool {
    !ctx.source_range(Span::new(a.min(b), a.max(b))).contains(is_line_break)
}

/// `astUtil.getFirstNodeInLine`: despite its name, the token before a node, not counting comments
/// or text tokens whose last line is blank.
///
/// [`is_node_first_in_line`] and `jsx-indent` call it.
///
/// @param start - Where the node starts.
pub fn token_before_in_line<'c>(source_code: &SourceCode<'c>, start: u32) -> Option<&'c Token> {
    let tokens = source_code.tokens();
    let before = &tokens[..tokens.partition_point(|token| token.end() <= start)];
    before.iter().rfind(|token| {
        token.kind() != Kind::JSXText
            || !source_code.value(token).rsplit('\n').next().is_some_and(is_blank)
    })
}

/// `astUtil.isNodeFirstInLine`: whether only whitespace precedes a node on its line.
///
/// Rules that indent or move a node call it.
///
/// @param start - Where the node starts.
pub fn is_node_first_in_line(source_code: &SourceCode, start: u32) -> bool {
    token_before_in_line(source_code, start)
        .is_none_or(|token| !source_code.is_same_line(token.end(), start))
}

/// Matches `/^\s*$/` in a JavaScript regular expression.
///
/// Called wherever an original tests text for whitespace only.
pub fn is_blank(text: &str) -> bool {
    text.chars().all(is_whitespace)
}

/// `node.name.name` of an attribute, as a message shows it.
///
/// Rules that name a prop in a message call it. For `a:b` the original passes a node, which the
/// message prints as an object.
pub fn attribute_name_data<'a>(name: &JSXAttributeName<'a>) -> &'a str {
    match name {
        JSXAttributeName::Identifier(identifier) => identifier.name.as_str(),
        JSXAttributeName::NamespacedName(_) => "[object Object]",
    }
}

/// Range that ESTree gives the expression of a `{}` container, which has no parentheses.
///
/// Rules that look at the lines or the text of the expression call it.
pub fn expression_span(expression: &JSXExpression) -> Span {
    expression.as_expression().map_or_else(
        || expression.span(),
        |expression: &Expression| expression.without_parentheses().span(),
    )
}

/// Text that `/^\s*/` matches on the line that holds `offset`. All of it is one UTF-16 unit per char.
///
/// Rules that align a bracket or a tag with a line call it.
pub fn leading_whitespace<'c>(source_code: &SourceCode<'c>, offset: u32) -> &'c str {
    let line = source_code.text_of(source_code.line_span(source_code.line_of(offset)));
    &line[..line.len() - line.trim_start_matches(is_whitespace).len()]
}

/// Where the line that holds `offset` starts. A fix that reindents a node replaces from here.
///
/// The original counts `loc.start.column` back from the node, which lands on the same offset.
pub fn line_start(source_code: &SourceCode, offset: u32) -> u32 {
    source_code.line_starts()[source_code.line_of(offset)]
}
