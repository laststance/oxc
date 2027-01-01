use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
#[expect(clippy::struct_excessive_bools, reason = "these are the options of ESLint")]
pub struct NoIrregularWhitespace {
    /// Allow them in comments.
    skip_comments: bool,
    /// Allow them in strings.
    skip_strings: bool,
    /// Allow them in template literals.
    skip_templates: bool,
    /// Allow them in regular expressions.
    #[serde(rename = "skipRegExps")]
    skip_reg_exps: bool,
    /// Allow them in JSX text.
    #[serde(rename = "skipJSXText")]
    skip_jsx_text: bool,
}

impl Default for NoIrregularWhitespace {
    fn default() -> Self {
        Self {
            skip_comments: false,
            skip_strings: true,
            skip_templates: false,
            skip_reg_exps: false,
            skip_jsx_text: false,
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows whitespace characters other than space, tab and line break.
    ///
    /// ### Why is this bad?
    ///
    /// They look like normal spaces but can break a parser or a text search.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// var a =\u{a0}1;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// var a = 1;
    /// ```
    NoIrregularWhitespace,
    eslint,
    correctness,
    tokens,
    config = NoIrregularWhitespace,
    version = "1.100.0",
    short_description = "Disallow irregular whitespace.",
);

/// Whitespace within a line that is not a space or a tab.
fn is_irregular_space(char: char) -> bool {
    matches!(
        char,
        '\u{b}' | '\u{c}' | '\u{85}' | '\u{feff}' | '\u{a0}' | '\u{1680}' | '\u{180e}' | '\u{2000}'
            ..='\u{200b}' | '\u{202f}' | '\u{205f}' | '\u{3000}'
    )
}

/// `ALL_IRREGULARS`, which also has the two line separators.
fn is_irregular(char: char) -> bool {
    is_irregular_space(char) || matches!(char, '\u{2028}' | '\u{2029}')
}

/// Moves each report of the first line one character to the left.
///
/// The parser of ESLint leaves the second byte order mark in, so the places of nodes count it. The
/// places in the text that the rule reads do not.
fn shift_first_line(text: &str, errors: &mut [Span]) {
    let end = text.find(['\n', '\r', '\u{2028}', '\u{2029}']).unwrap_or(text.len());
    #[expect(clippy::cast_possible_truncation, reason = "a character has four bytes at most")]
    let before = |offset: u32| {
        text[..offset as usize].chars().next_back().map_or(0, |char| char.len_utf8() as u32)
    };
    for error in errors.iter_mut().filter(|error| error.start as usize <= end) {
        error.start -= before(error.start);
        // A line separator ends at the start of the next line
        if error.end as usize <= end {
            error.end -= before(error.end);
        }
    }
}

impl NoIrregularWhitespace {
    /// The part of the file in which the options allow the characters, if the node has one.
    fn skipped(&self, kind: AstKind, ctx: &LintContext) -> Option<Span> {
        let span = kind.span();
        let is_skipped = match kind {
            AstKind::StringLiteral(_) => self.skip_strings,
            AstKind::RegExpLiteral(_) => self.skip_reg_exps,
            AstKind::TemplateElement(_) => self.skip_templates,
            AstKind::JSXText(_) => self.skip_jsx_text,
            _ => false,
        };
        (is_skipped && ctx.source_range(span).contains(is_irregular)).then_some(span)
    }
}

impl Rule for NoIrregularWhitespace {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        let text = ctx.source_text();
        // ESLint removes a byte order mark before it reads the file, and a second one from the text that
        // rules get
        let marks = text.chars().take(2).take_while(|char| *char == '\u{feff}').count();
        let start = marks * '\u{feff}'.len_utf8();
        // Only two of the characters are ASCII, and most files are nothing else
        let is_clean = if text[start..].is_ascii() {
            memchr::memchr2(0x0B, 0x0C, text.as_bytes()).is_none()
        } else {
            !text[start..].contains(is_irregular)
        };
        if is_clean {
            return;
        }

        let mut errors = Vec::new();
        let mut run_start = None;
        #[expect(clippy::cast_possible_truncation, reason = "a file is not larger than 4 GB")]
        for (offset, char) in text.char_indices().skip_while(|(offset, _)| *offset < start) {
            if is_irregular_space(char) {
                run_start.get_or_insert(offset as u32);
                continue;
            }
            if let Some(run_start) = run_start.take() {
                errors.push(Span::new(run_start, offset as u32));
            }
            // A line separator is one report of its own
            if matches!(char, '\u{2028}' | '\u{2029}') {
                errors.push(Span::sized(offset as u32, char.len_utf8() as u32));
            }
        }
        #[expect(clippy::cast_possible_truncation, reason = "a file is not larger than 4 GB")]
        if let Some(run_start) = run_start {
            errors.push(Span::new(run_start, text.len() as u32));
        }

        if marks == 2 {
            shift_first_line(text, &mut errors);
        }

        // The parts of the file that the options allow, in any order
        let mut skipped: Vec<Span> =
            ctx.nodes().iter().filter_map(|node| self.skipped(node.kind(), ctx)).collect();
        if self.skip_comments {
            let source_code = ctx.source_code();
            skipped.extend(
                source_code
                    .comment_spans()
                    .filter(|span| ctx.source_range(*span).contains(is_irregular)),
            );
        }
        // One pass over both lists. A skipped part can hold others, so keep the furthest end.
        skipped.sort_unstable_by_key(|span| span.start);
        let mut skipped = skipped.into_iter().peekable();
        let mut skipped_until = 0;
        for error in errors {
            while let Some(span) = skipped.next_if(|span| span.start <= error.start) {
                skipped_until = skipped_until.max(span.end);
            }
            if error.start >= skipped_until {
                ctx.diagnostic(
                    OxcDiagnostic::warn("Irregular whitespace not allowed.").with_label(error),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoIrregularWhitespace>();
}
