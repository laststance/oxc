use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::Comment;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::{SourceCode, source_code::is_whitespace, utils::comments::is_tool_comment},
    rule::{Rule, TupleRuleConfig},
};

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct MultilineCommentStyle(Style, Options);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum Style {
    /// One block comment with an aligned `*` before each line.
    #[default]
    StarredBlock,
    /// One block comment without `*` before each line.
    BareBlock,
    /// Consecutive line comments.
    SeparateLines,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct Options {
    /// Whether `separate-lines` also applies to JSDoc comments.
    #[serde(rename = "checkJSDoc")]
    check_js_doc: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces one style for comments that span several lines.
    ///
    /// ### Why is this bad?
    ///
    /// JavaScript has several ways to write a long comment. Mixed styles distract the reader from
    /// what the comments say.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// // this line
    /// // calls foo()
    /// foo();
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// /*
    ///  * this line
    ///  * calls foo()
    ///  */
    /// foo();
    /// ```
    MultilineCommentStyle,
    eslint,
    style,
    tokens,
    fix = conditional_fix,
    config = MultilineCommentStyle,
    version = "1.100.0",
    short_description = "Enforce a particular style for multiline comments.",
);

impl Rule for MultilineCommentStyle {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Self>>(value).map(TupleRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        let source_code = ctx.source_code();
        for group in comment_groups(&source_code) {
            let group = Group { comments: group, source_code: &source_code, ctx };
            match self.0 {
                Style::StarredBlock => group.check_starred_block(),
                Style::BareBlock => group.check_bare_block(),
                Style::SeparateLines => group.check_separate_lines(self.1.check_js_doc),
            }
        }
    }
}

/// Joins consecutive line comments. Every other comment gets a group of its own.
fn comment_groups<'c>(source_code: &SourceCode<'c>) -> Vec<Vec<&'c Comment>> {
    let line_of = |offset| source_code.line_of(offset);
    let mut groups: Vec<Vec<&Comment>> = vec![];
    for comment in source_code.comments() {
        let before = source_code.token_or_comment_before(comment.span.start);
        let first_line = line_of(comment.span.start);
        if is_tool_comment(source_code.text_of(comment.content_span()))
            || before.is_some_and(|before| line_of(before.end) == first_line)
        {
            continue;
        }
        if let Some(group) = groups.last_mut()
            && let Some(previous) = group.last()
            && comment.is_line()
            && previous.is_line()
            && before == Some(previous.span)
            && line_of(previous.span.end) + 1 == first_line
        {
            group.push(comment);
        } else {
            groups.push(vec![comment]);
        }
    }
    // A single comment on one line has no style to check
    groups.retain(|group| {
        group.len() > 1 || line_of(group[0].span.start) != line_of(group[0].span.end)
    });
    groups
}

struct Group<'a, 'c> {
    pub comments: Vec<&'c Comment>,
    pub source_code: &'c SourceCode<'c>,
    pub ctx: &'c LintContext<'a>,
}

impl<'c> Group<'_, 'c> {
    fn first(&self) -> &'c Comment {
        self.comments[0]
    }

    /// Text of the first comment without `/*` and `*/`.
    fn value(&self) -> &'c str {
        self.source_code.text_of(self.first().content_span())
    }

    /// Span of all comments in the group.
    fn span(&self) -> Span {
        let last = self.comments[self.comments.len() - 1];
        Span::new(self.first().span.start, last.span.end)
    }

    /// Span of the opening `/*`.
    fn opening(&self) -> Span {
        Span::sized(self.first().span.start, 2)
    }

    /// Whitespace before the first comment.
    fn initial_offset(&self) -> &'c str {
        let start = self.first().span.start;
        let line = self.source_code.line_span(self.source_code.line_of(start));
        self.source_code.text_of(Span::new(line.start, start))
    }

    fn report(&self, message: &'static str, label: Span, replaced: Span, text: String) {
        self.ctx.diagnostic_with_fix(OxcDiagnostic::warn(message).with_label(label), |fixer| {
            fixer.replace(replaced, text)
        });
    }

    fn check_starred_block(&self) {
        let lines = self.lines();
        if lines.iter().any(|line| line.contains("*/")) {
            return;
        }
        if self.comments.len() == 1 {
            self.check_stars();
            return;
        }
        let message = "Expected a block comment instead of consecutive line comments.";
        // A line that starts with `/` would end the block right after its star
        if lines.iter().any(|line| line.starts_with('/')) {
            self.ctx.diagnostic(OxcDiagnostic::warn(message).with_label(self.span()));
            return;
        }
        let offset = self.initial_offset();
        let mut text = String::from("/*\n");
        for line in lines {
            text.extend([offset, " * ", &line, "\n"]);
        }
        text.extend([offset, " */"]);
        self.report(message, self.span(), self.span(), text);
    }

    /// Checks that a block comment opens and closes on lines of its own, with a star on each line.
    fn check_stars(&self) {
        let span = self.first().span;
        let value = self.value();
        let lines = split_lines(value);
        let prefix = format!("{} *", self.initial_offset());

        if !is_blank(lines[0].strip_prefix('*').unwrap_or(lines[0])) {
            let end = span.start + if value.starts_with('*') { 3 } else { 2 };
            let at = Span::empty(end);
            let message = "Expected a linebreak after '/*'.";
            self.report(message, self.opening(), at, format!("\n{prefix}"));
        }
        if !is_blank(lines[lines.len() - 1]) {
            let closing = Span::new(span.end - 2, span.end);
            let message = "Expected a linebreak before '*/'.";
            self.report(message, closing, closing, format!("\n{prefix}/"));
        }

        let first_line = self.source_code.line_of(span.start);
        for line in first_line + 1..=self.source_code.line_of(span.end) {
            let line_span = self.source_code.line_span(line);
            let text = self.source_code.text_of(line_span);
            if text.starts_with(&prefix) {
                continue;
            }
            let indent = leading_whitespace(text);
            if text[indent.len()..].starts_with('*') {
                #[expect(clippy::cast_possible_truncation, reason = "files are under 4 GiB")]
                let replaced = Span::sized(line_span.start, indent.len() as u32 + 1);
                let message = "Expected this line to be aligned with the start of the comment.";
                self.report(message, line_span, replaced, prefix.clone());
            } else {
                #[expect(clippy::cast_possible_truncation, reason = "files are under 4 GiB")]
                let replaced = Span::sized(line_span.start, indent.len() as u32);
                let offset = self.text_offset(&lines, text, indent);
                let message = "Expected a '*' at the start of this line.";
                self.report(message, line_span, replaced, format!("{prefix}{offset}"));
            }
        }
    }

    /// Whitespace to put between a new star and the text of its line.
    ///
    /// The first line with text decides, so the text keeps its indentation relative to that line.
    fn text_offset(&self, lines: &[&str], text: &str, indent: &str) -> String {
        let Some(index) = lines.iter().position(|line| !is_blank(line)) else {
            // The original writes its unset variable into the file if the comment has no text
            return "undefined".to_string();
        };
        let line = self.source_code.line_of(self.first().span.start) + index;
        let model = self.source_code.text_of(self.source_code.line_span(line));
        let after_indent = &model[leading_whitespace(model).len()..];
        let after_star = after_indent
            .strip_prefix("/*")
            .or_else(|| after_indent.strip_prefix('*'))
            .unwrap_or(after_indent);
        let has_star = after_star.len() < after_indent.len();
        let space = if has_star { leading_whitespace(after_star) } else { "" };
        let prefix_length =
            model.chars().count() - after_star.chars().count() + space.chars().count();

        let mut offset: String = indent.chars().skip(prefix_length).collect();
        offset.push_str(space);
        // Without a space the star and a `/` would end the comment
        if offset.is_empty() && text[indent.len()..].starts_with('/') {
            offset.push(' ');
        }
        offset
    }

    fn check_separate_lines(&self, check_js_doc: bool) {
        let is_js_doc = self.is_js_doc();
        if self.first().is_line() || (is_js_doc && !check_js_doc) {
            return;
        }
        let end = self.first().span.end;
        let has_code_after = self
            .source_code
            .token_or_comment_after(end)
            .is_some_and(|after| self.source_code.is_same_line(end, after.start));
        if has_code_after {
            return;
        }
        let mut lines = self.lines();
        if is_js_doc {
            lines.pop();
            lines.remove(0);
        }
        let lines: Vec<_> = lines.iter().map(|line| format!("// {line}")).collect();
        self.report(
            "Expected multiple line comments instead of a block comment.",
            self.opening(),
            self.first().span,
            lines.join(&format!("\n{}", self.initial_offset())),
        );
    }

    fn check_bare_block(&self) {
        if self.is_js_doc() {
            return;
        }
        let (message, label) = if self.first().is_line() {
            ("Expected a block comment instead of consecutive line comments.", self.span())
        } else if self.is_starred() {
            ("Expected a block comment without padding stars.", self.opening())
        } else {
            return;
        };
        let lines = self.lines();
        if self.first().is_line() && lines.iter().any(|line| line.contains("*/")) {
            return;
        }
        let text = lines.join(&format!("\n{}   ", self.initial_offset()));
        self.report(message, label, self.span(), format!("/* {text} */"));
    }

    /// Whether every line between the first and the last one starts with a star.
    fn is_starred(&self) -> bool {
        let lines = split_lines(self.value());
        let last = lines.len() - 1;
        self.first().is_block()
            && lines.iter().enumerate().all(|(index, line)| {
                if index == 0 || index == last {
                    is_blank(line)
                } else {
                    line.trim_start_matches(is_whitespace).starts_with('*')
                }
            })
    }

    fn is_js_doc(&self) -> bool {
        let lines = split_lines(self.value());
        self.first().is_block()
            && lines[0].strip_prefix('*').is_some_and(is_blank)
            && is_blank(lines[lines.len() - 1])
            && lines[1..lines.len() - 1].iter().all(|line| leading_whitespace(line).contains(' '))
    }

    /// Text of each line without comment syntax and without shared indentation.
    fn lines(&self) -> Vec<String> {
        if self.first().is_line() {
            let lines: Vec<_> = self
                .comments
                .iter()
                .map(|comment| self.source_code.text_of(comment.content_span()))
                .collect();
            return without_shared_space(&lines);
        }
        let lines = split_lines(self.value());
        if self.is_starred() {
            let texts: Vec<_> = lines
                .get(1..lines.len() - 1)
                .unwrap_or_default()
                .iter()
                .map(|line| {
                    let text = line.trim_start_matches(is_whitespace);
                    text.strip_prefix('*').unwrap_or(text)
                })
                .collect();
            return without_shared_space(&texts);
        }
        self.bare_block_lines(&lines)
    }

    /// Strips the indentation of a block comment that has no star on each line.
    fn bare_block_lines(&self, lines: &[&str]) -> Vec<String> {
        // Text after `/* ` starts three columns after the comment itself
        let leading: Vec<char> = self.initial_offset().chars().chain("   ".chars()).collect();
        let split = |line: &str| -> (Vec<char>, String) {
            let line = if is_blank(line) { "" } else { line };
            let text = line.trim_start_matches(is_whitespace);
            let text = text.strip_prefix('*').unwrap_or(text).trim_start_matches(is_whitespace);
            (line[..line.len() - text.len()].chars().collect(), text.to_string())
        };
        // The line that sticks out most to the left moves all deeper lines to the right
        let shift = lines
            .iter()
            .skip(1)
            .filter(|line| !is_blank(line))
            .map(|line| leading.len().saturating_sub(split(line).0.len()))
            .max()
            .unwrap_or(0);
        lines
            .iter()
            .map(|line| {
                let (indent, text) = split(line);
                if indent.len() <= leading.len() {
                    return text;
                }
                let kept = (shift + indent.len() - leading.len()).min(indent.len());
                indent[indent.len() - kept..]
                    .iter()
                    .chain(&text.chars().collect::<Vec<_>>())
                    .collect()
            })
            .collect()
    }
}

/// Removes one space from every line, if all lines with text start with one.
fn without_shared_space(lines: &[&str]) -> Vec<String> {
    let is_shared = lines.iter().filter(|line| !is_blank(line)).all(|line| line.starts_with(' '));
    lines
        .iter()
        .map(|line| if is_shared { line.strip_prefix(' ').unwrap_or(line) } else { line })
        .map(ToString::to_string)
        .collect()
}

fn split_lines(text: &str) -> Vec<&str> {
    let mut lines = vec![];
    let mut rest = text;
    while let Some(index) = rest.find(['\n', '\r', '\u{2028}', '\u{2029}']) {
        lines.push(&rest[..index]);
        let mut after = rest[index..].chars();
        if after.next() == Some('\r') && after.as_str().starts_with('\n') {
            after.next();
        }
        rest = after.as_str();
    }
    lines.push(rest);
    lines
}

fn is_blank(line: &str) -> bool {
    line.chars().all(is_whitespace)
}

fn leading_whitespace(line: &str) -> &str {
    &line[..line.len() - line.trim_start_matches(is_whitespace).len()]
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<MultilineCommentStyle>();
}
