//! Changes the output of `oxc_formatter` where Prettier has another layout for common code.
//!
//! `oxc_formatter` belongs to upstream, which keeps its own layout for these on purpose. So the two
//! functions here work on the formatted text. Each one reads it again, and only if it has such a place.

use std::ops::Range;

use oxc_allocator::Allocator;
use oxc_ast::{
    Comment,
    ast::{
        ChainElement, Expression, Program, ReturnStatement, TSUnionType, TemplateElement,
        ThrowStatement, YieldExpression,
    },
};
use oxc_ast_visit::{Visit, walk};
use oxc_formatter::JsFormatOptions;
use oxc_formatter_core::{IndentStyle, text_width};
use oxc_parser::Source;
use oxc_span::{GetSpan, SourceType, Span};

/// Gives `text` the layout of Prettier 3.9 and later.
///
/// `prettier_format::format` calls it with everything that the formatter wrote.
pub fn like_prettier(text: String, source_type: SourceType, options: &JsFormatOptions) -> String {
    let layout = Layout {
        line_ending: std::str::from_utf8(options.line_ending.as_bytes()).unwrap_or("\n"),
        options,
    };
    let text = layout.move_unions(text, source_type);
    layout.wrap_arguments_with_comments(text, source_type)
}

struct Layout<'o> {
    line_ending: &'static str,
    options: &'o JsFormatOptions,
}

/// Text that takes the place of a range.
type Edit = (Range<usize>, String);

impl Layout<'_> {
    /// Puts the members of a broken union on one line, if they fit there.
    ///
    /// The formatter gives each member a line of its own. Prettier first tries the line behind the break:
    /// ```ts
    /// type A =
    ///   "first" | "second";
    /// ```
    fn move_unions(&self, text: String, source_type: SourceType) -> String {
        if !text.lines().any(|line| line.trim_start().starts_with("| ")) {
            return text;
        }
        let allocator = Allocator::default();
        let Some(program) = read(&text, source_type, &allocator) else { return text };
        let mut unions = Unions { layout: self, text: &text, edits: vec![] };
        unions.visit_program(&program);
        apply(&text, unions.edits)
    }

    /// The edit for one union, if its members fit on one line.
    fn move_union(&self, text: &str, union: &TSUnionType<'_>) -> Option<Edit> {
        let first = offset(union.types.first()?.span().start);
        let line_start = text[..first].rfind(self.line_ending)? + self.line_ending.len();
        let (indent, leading) = split_pipe(&text[line_start..first])?;
        let mut flat = leading.to_string();
        for pair in union.types.windows(2) {
            let (end, next) = (offset(pair[0].span().end), offset(pair[1].span().start));
            flat.push_str(&text[offset(pair[0].span().start)..end]);
            let (trailing, line) = text[end..next].split_once(self.line_ending)?;
            let (_, leading) = split_pipe(line)?;
            flat.push_str(trailing);
            flat.push_str(" | ");
            flat.push_str(leading);
        }
        let last = union.types.last()?.span();
        flat.push_str(&text[offset(last.start)..offset(last.end)]);
        // A member with a line break, or a comment that reaches to the end of its line
        if flat.contains(self.line_ending) || flat.contains("//") && has_line_comment(text, union) {
            return None;
        }
        let rest = text[offset(last.end)..].split(self.line_ending).next().unwrap_or_default();
        let line = format!("{indent}{flat}{}", before_next_break(rest));
        (text_width(&line, self.options.indent_width) <= u32::from(self.options.line_width.value()))
            .then(|| (line_start + indent.len()..offset(last.end), flat))
    }

    /// Puts parentheses around what a `return`, `throw` or `yield` has behind it, if a comment stands
    /// on a line of its own before a `.` in it:
    /// ```js
    /// return (
    ///   words
    ///     // c
    ///     .filter(Boolean)
    /// );
    /// ```
    fn wrap_arguments_with_comments(&self, text: String, source_type: SourceType) -> String {
        let mut lines = text.lines().map(str::trim_start);
        // A comment that ends its line, and a member behind it
        let is_comment = |line: &str| line.starts_with("//") || line.ends_with("*/");
        let mut is_behind_comment = false;
        let has_such_member = lines.any(|line| {
            let is_member = line.starts_with('.') || line.starts_with("?.");
            let found = is_behind_comment && is_member;
            is_behind_comment = is_comment(line);
            found
        });
        if !has_such_member {
            return text;
        }
        let allocator = Allocator::default();
        let Some(program) = read(&text, source_type, &allocator) else { return text };
        let mut arguments =
            Arguments { text: &text, comments: &program.comments, found: vec![], fixed: vec![] };
        arguments.visit_program(&program);
        let mut edits = vec![];
        for argument in arguments.found {
            self.wrap(&text, argument, &program.comments, &arguments.fixed, &mut edits);
        }
        apply(&text, edits)
    }

    fn wrap(
        &self,
        text: &str,
        argument: Span,
        comments: &[Comment],
        fixed: &[Span],
        edits: &mut Vec<Edit>,
    ) {
        let (start, end) = (offset(argument.start), offset(argument.end));
        let line_start = text[..start].rfind(['\n', '\r']).map_or(0, |at| at + 1);
        let line = &text[line_start..start];
        let indent = &line[..line.len() - line.trim_start().len()];
        let step = match self.options.indent_style {
            IndentStyle::Tab => "\t".to_string(),
            IndentStyle::Space => " ".repeat(usize::from(self.options.indent_width.value())),
        };
        edits.push((start..start, format!("({}{indent}{step}", self.line_ending)));
        for (at, _) in text[start..end].match_indices(self.line_ending) {
            let at = start + at + self.line_ending.len();
            let is_inside = |span: &Span| offset(span.start) < at && at <= offset(span.end);
            // Text of a template literal and of a comment stays where it is
            let is_fixed = fixed.iter().any(is_inside)
                || comments.iter().any(|comment| comment.is_block() && is_inside(&comment.span));
            if !is_fixed && !text[at..].starts_with(self.line_ending) {
                edits.push((at..at, step.clone()));
            }
        }
        edits.push((end..end, format!("{}{indent})", self.line_ending)));
    }
}

fn offset(position: u32) -> usize {
    position as usize
}

/// Reads formatted text again. What the formatter wrote has no error that the source did not have.
fn read<'a>(
    text: &'a str,
    source_type: SourceType,
    allocator: &'a Allocator,
) -> Option<&'a Program<'a>> {
    let parsed = Source::from_str(text, source_type, allocator).parse();
    (!parsed.fatal_error).then(|| &*allocator.alloc(parsed.program))
}

/// Splits `  | /* c */ ` into its indentation and what stands behind the `| `.
fn split_pipe(line: &str) -> Option<(&str, &str)> {
    let rest = line.trim_start_matches([' ', '\t']);
    Some((&line[..line.len() - rest.len()], rest.strip_prefix("| ")?))
}

/// The part of a line up to the place where Prettier can break it next. Only that part has to fit.
fn before_next_break(rest: &str) -> &str {
    let rest = rest.split(" //").next().unwrap_or_default();
    rest.find(['=', '(', '{', '[']).map_or(rest, |at| &rest[..=at])
}

/// Whether `//` in a union starts a comment, and is not the part of a string.
fn has_line_comment(text: &str, union: &TSUnionType<'_>) -> bool {
    text[offset(union.span.start)..offset(union.span.end)].lines().any(|line| {
        let behind_strings = line.rfind(['"', '\'', '`']).map_or(line, |at| &line[at..]);
        behind_strings.contains("//")
    })
}

fn apply(text: &str, mut edits: Vec<Edit>) -> String {
    edits.sort_by_key(|(range, _)| range.start);
    let mut result = String::with_capacity(text.len());
    let mut last = 0;
    for (range, new) in edits {
        result.push_str(&text[last..range.start]);
        result.push_str(&new);
        last = range.end;
    }
    result.push_str(&text[last..]);
    result
}

struct Unions<'t> {
    layout: &'t Layout<'t>,
    text: &'t str,
    edits: Vec<Edit>,
}

impl<'a> Visit<'a> for Unions<'_> {
    fn visit_ts_union_type(&mut self, it: &TSUnionType<'a>) {
        match self.layout.move_union(self.text, it) {
            // A union inside of it is on one line already
            Some(edit) => self.edits.push(edit),
            None => walk::walk_ts_union_type(self, it),
        }
    }
}

struct Arguments<'t> {
    text: &'t str,
    comments: &'t [Comment],
    found: Vec<Span>,
    /// Text that cannot move, such as the one in template literals.
    fixed: Vec<Span>,
}

impl Arguments<'_> {
    fn check(&mut self, argument: &Expression<'_>) {
        if self.has_comment_before_member(argument) {
            self.found.push(argument.span());
        }
    }

    /// Whether a comment has a line of its own before the `.` of a member on the left edge.
    fn has_comment_before_member(&self, expression: &Expression<'_>) -> bool {
        let mut next = Some(expression);
        while let Some(expression) = next {
            let member = match expression {
                Expression::StaticMemberExpression(it) => Some((&it.object, it.property.span)),
                Expression::ChainExpression(it) => match &it.expression {
                    ChainElement::StaticMemberExpression(it) => {
                        Some((&it.object, it.property.span))
                    }
                    _ => None,
                },
                _ => None,
            };
            if let Some((object, property)) = member
                && self.has_own_line_comment(object.span().end, property.start)
            {
                return true;
            }
            next = left_of(expression);
        }
        false
    }

    fn has_own_line_comment(&self, start: u32, end: u32) -> bool {
        let first = self.comments.partition_point(|comment| comment.span.start < start);
        self.comments[first..].iter().take_while(|comment| comment.span.end <= end).any(|comment| {
            let before = self.text[..offset(comment.span.start)].trim_end_matches([' ', '\t']);
            let behind = self.text[offset(comment.span.end)..].trim_start_matches([' ', '\t']);
            before.ends_with(['\n', '\r']) && behind.starts_with(['\n', '\r'])
        })
    }
}

/// The expression that an expression starts with.
fn left_of<'e, 'a>(expression: &'e Expression<'a>) -> Option<&'e Expression<'a>> {
    Some(match expression {
        Expression::SequenceExpression(it) => it.expressions.first()?,
        Expression::StaticMemberExpression(it) => &it.object,
        Expression::ComputedMemberExpression(it) => &it.object,
        Expression::PrivateFieldExpression(it) => &it.object,
        Expression::TaggedTemplateExpression(it) => &it.tag,
        Expression::CallExpression(it) => &it.callee,
        Expression::ConditionalExpression(it) => &it.test,
        Expression::TSAsExpression(it) => &it.expression,
        Expression::TSSatisfiesExpression(it) => &it.expression,
        Expression::TSNonNullExpression(it) => &it.expression,
        Expression::TSInstantiationExpression(it) => &it.expression,
        Expression::BinaryExpression(it) => &it.left,
        Expression::LogicalExpression(it) => &it.left,
        Expression::ChainExpression(it) => match &it.expression {
            ChainElement::CallExpression(it) => &it.callee,
            ChainElement::TSNonNullExpression(it) => &it.expression,
            ChainElement::StaticMemberExpression(it) => &it.object,
            ChainElement::ComputedMemberExpression(it) => &it.object,
            ChainElement::PrivateFieldExpression(it) => &it.object,
        },
        _ => return None,
    })
}

impl<'a> Visit<'a> for Arguments<'_> {
    fn visit_return_statement(&mut self, it: &ReturnStatement<'a>) {
        if let Some(argument) = &it.argument {
            self.check(argument);
        }
        walk::walk_return_statement(self, it);
    }

    fn visit_throw_statement(&mut self, it: &ThrowStatement<'a>) {
        self.check(&it.argument);
        walk::walk_throw_statement(self, it);
    }

    fn visit_yield_expression(&mut self, it: &YieldExpression<'a>) {
        if let Some(argument) = &it.argument {
            self.check(argument);
        }
        walk::walk_yield_expression(self, it);
    }

    fn visit_template_element(&mut self, it: &TemplateElement<'a>) {
        self.fixed.push(it.span);
    }
}
