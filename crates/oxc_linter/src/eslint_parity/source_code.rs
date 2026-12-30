use std::cell::OnceCell;

use oxc_ast::Comment;
use oxc_parser::{Kind, Token};
use oxc_span::Span;

use super::FileCache;

/// A token or a comment, for the rules that walk both together.
#[derive(Debug, Clone, Copy)]
pub enum TokenOrComment<'c> {
    Token(&'c Token),
    Comment(&'c Comment),
}

impl TokenOrComment<'_> {
    /// Range of either one, for rules that only need positions.
    pub fn span(self) -> Span {
        match self {
            Self::Token(token) => token.span(),
            Self::Comment(comment) => comment.span,
        }
    }

    /// Kind of the token, or `None` for a comment.
    pub fn kind(self) -> Option<Kind> {
        match self {
            Self::Token(token) => Some(token.kind()),
            Self::Comment(_) => None,
        }
    }

    /// Whether this is a `//` comment, which some spacing checks leave alone.
    pub fn is_line_comment(self) -> bool {
        matches!(self, Self::Comment(comment) if comment.is_line())
    }
}

/// Tokens, comments and lines of a file, with the lookups that ESLint's `SourceCode` offers.
///
/// Rules about spacing and punctuation read this, because the AST holds no tokens.
/// `LintContext::source_code` creates it. It is cheap to create again, because the line index is kept
/// for the whole file.
///
/// Offsets are UTF-8 bytes. A token is never a comment here, same as in ESLint.
pub struct SourceCode<'c> {
    text: &'c str,
    tokens: &'c [Token],
    comments: &'c [Comment],
    line_starts: &'c OnceCell<Vec<u32>>,
}

impl<'c> SourceCode<'c> {
    pub fn new(
        text: &'c str,
        tokens: &'c [Token],
        comments: &'c [Comment],
        cache: &'c FileCache<'_>,
    ) -> Self {
        // ESLint has no end-of-file token
        let end = tokens.iter().rposition(|token| token.kind() != Kind::Eof).map_or(0, |i| i + 1);
        Self { text, tokens: &tokens[..end], comments, line_starts: &cache.line_starts }
    }

    pub fn text(&self) -> &'c str {
        self.text
    }

    pub fn text_of(&self, span: Span) -> &'c str {
        span.source_text(self.text)
    }

    /// Text of a token, which ESLint calls `token.value`.
    pub fn value(&self, token: &Token) -> &'c str {
        self.text_of(token.span())
    }

    pub fn tokens(&self) -> &'c [Token] {
        self.tokens
    }

    pub fn comments(&self) -> &'c [Comment] {
        self.comments
    }

    /// Span of the `#!` line, which ESLint counts as a comment and Oxc does not.
    pub fn hashbang(&self) -> Option<Span> {
        let text = self.text.strip_prefix('\u{feff}').unwrap_or(self.text);
        if !text.starts_with("#!") {
            return None;
        }
        let start = self.text.len() - text.len();
        let length = text.find(is_line_break).unwrap_or(text.len());
        #[expect(clippy::cast_possible_truncation, reason = "files are under 4 GiB")]
        Some(Span::new(start as u32, (start + length) as u32))
    }

    /// Spans of all comments, and of the `#!` line. ESLint's `getAllComments` returns both.
    pub fn comment_spans(&self) -> impl Iterator<Item = Span> + '_ {
        self.hashbang().into_iter().chain(self.comments.iter().map(|comment| comment.span))
    }

    /// Tokens and comments in source order, which ESLint calls `tokensAndComments`.
    pub fn tokens_and_comments(
        &self,
    ) -> impl Iterator<Item = TokenOrComment<'c>> + Clone + use<'c> {
        let mut tokens = self.tokens.iter().peekable();
        let mut comments = self.comments.iter().peekable();
        std::iter::from_fn(move || {
            let comment_is_next = match (tokens.peek(), comments.peek()) {
                (Some(token), Some(comment)) => comment.span.start < token.start(),
                (token, _) => token.is_none(),
            };
            if comment_is_next {
                comments.next().map(TokenOrComment::Comment)
            } else {
                tokens.next().map(TokenOrComment::Token)
            }
        })
    }

    /// Tokens that lie fully inside `span`.
    pub fn tokens_in(&self, span: Span) -> &'c [Token] {
        let from = self.tokens.partition_point(|token| token.start() < span.start);
        let to = self.tokens.partition_point(|token| token.end() <= span.end);
        &self.tokens[from..to.max(from)]
    }

    pub fn first_token(&self, span: Span) -> Option<&'c Token> {
        self.tokens_in(span).first()
    }

    pub fn last_token(&self, span: Span) -> Option<&'c Token> {
        self.tokens_in(span).last()
    }

    /// Last token that ends at or before `offset`.
    pub fn token_before(&self, offset: u32) -> Option<&'c Token> {
        let index = self.tokens.partition_point(|token| token.end() <= offset);
        index.checked_sub(1).map(|index| &self.tokens[index])
    }

    /// First token that starts at or after `offset`.
    pub fn token_after(&self, offset: u32) -> Option<&'c Token> {
        self.tokens.get(self.tokens.partition_point(|token| token.start() < offset))
    }

    /// First token of the given kind that starts at or after `offset`.
    pub fn token_after_of(&self, offset: u32, kind: Kind) -> Option<&'c Token> {
        let from = self.tokens.partition_point(|token| token.start() < offset);
        self.tokens[from..].iter().find(|token| token.kind() == kind)
    }

    /// Last token of the given kind that ends at or before `offset`.
    pub fn token_before_of(&self, offset: u32, kind: Kind) -> Option<&'c Token> {
        let to = self.tokens.partition_point(|token| token.end() <= offset);
        self.tokens[..to].iter().rfind(|token| token.kind() == kind)
    }

    /// Comments that lie fully inside `span`, with their `//` or `/*`.
    pub fn comments_in(&self, span: Span) -> &'c [Comment] {
        let from = self.comments.partition_point(|comment| comment.span.start < span.start);
        let to = self.comments.partition_point(|comment| comment.span.end <= span.end);
        &self.comments[from..to.max(from)]
    }

    /// Comments between the token before `offset` and `offset`, like ESLint's `getCommentsBefore`.
    pub fn comments_before(&self, offset: u32) -> &'c [Comment] {
        let start = self.token_before(offset).map_or(0, Token::end);
        self.comments_in(Span::new(start, offset))
    }

    /// Comments between `offset` and the token after it. Mirrors `getCommentsAfter`.
    pub fn comments_after(&self, offset: u32) -> &'c [Comment] {
        let to = self.token_after(offset).map_or_else(|| self.end(), Token::start);
        self.comments_in(Span::new(offset, to))
    }

    /// Last token that ends at or before `offset` and passes `filter`.
    pub fn find_token_before(
        &self,
        offset: u32,
        filter: impl Fn(&Token) -> bool,
    ) -> Option<&'c Token> {
        let to = self.tokens.partition_point(|token| token.end() <= offset);
        self.tokens[..to].iter().rfind(|token| filter(token))
    }

    /// First token that starts at or after `offset` and passes `filter`.
    pub fn find_token_after(
        &self,
        offset: u32,
        filter: impl Fn(&Token) -> bool,
    ) -> Option<&'c Token> {
        let from = self.tokens.partition_point(|token| token.start() < offset);
        self.tokens[from..].iter().find(|token| filter(token))
    }

    pub fn comments_exist_between(&self, start: u32, end: u32) -> bool {
        start < end && !self.comments_in(Span::new(start, end)).is_empty()
    }

    /// Span of the token or comment that ends at or before `offset`. The `#!` line counts.
    pub fn token_or_comment_before(&self, offset: u32) -> Option<Span> {
        let token = self.token_before(offset).map(Token::span);
        let index = self.comments.partition_point(|comment| comment.span.end <= offset);
        let comment = index.checked_sub(1).map(|index| self.comments[index].span);
        match (token, comment) {
            (Some(token), Some(comment)) => {
                Some(if comment.end > token.end { comment } else { token })
            }
            (token, comment) => {
                token.or(comment).or_else(|| self.hashbang().filter(|line| line.end <= offset))
            }
        }
    }

    /// Span of the token or comment that starts at or after `offset`.
    pub fn token_or_comment_after(&self, offset: u32) -> Option<Span> {
        let token = self.token_after(offset).map(Token::span);
        let index = self.comments.partition_point(|comment| comment.span.start < offset);
        let comment = self.comments.get(index).map(|comment| comment.span);
        match (token, comment) {
            (Some(token), Some(comment)) => {
                Some(if comment.start < token.start { comment } else { token })
            }
            (token, comment) => token.or(comment),
        }
    }

    /// Whether whitespace separates two neighbors. Text inside comments does not count.
    pub fn is_space_between(&self, start: u32, end: u32) -> bool {
        let mut at = start;
        while at < end {
            let Some(next) = self.token_or_comment_after(at) else { return at < end };
            let next_start = next.start.min(end);
            if self.text[at as usize..next_start as usize].contains(is_whitespace) {
                return true;
            }
            at = next.end.max(at + 1);
        }
        false
    }

    /// Offsets where each line starts. ESLint also breaks lines at U+2028 and U+2029.
    ///
    /// The first line starts after a byte order mark, because ESLint removes it before linting.
    pub fn line_starts(&self) -> &[u32] {
        self.line_starts.get_or_init(|| {
            let bytes = self.text.as_bytes();
            let mut starts = vec![if self.text.starts_with('\u{feff}') { 3 } else { 0 }];
            for (index, byte) in bytes.iter().enumerate() {
                let length = match byte {
                    b'\n' => 1,
                    // `\r\n` is one break, counted at the `\n`
                    b'\r' if bytes.get(index + 1) != Some(&b'\n') => 1,
                    0xE2 if matches!(
                        bytes.get(index + 1..index + 3),
                        Some([0x80, 0xA8 | 0xA9])
                    ) =>
                    {
                        3
                    }
                    _ => continue,
                };
                #[expect(clippy::cast_possible_truncation, reason = "files are under 4 GiB")]
                starts.push((index + length) as u32);
            }
            starts
        })
    }

    /// Zero-based line that holds `offset`.
    pub fn line_of(&self, offset: u32) -> usize {
        self.line_starts().partition_point(|start| *start <= offset).saturating_sub(1)
    }

    /// Zero-based column in UTF-16 units, the way ESLint counts.
    pub fn column_of(&self, offset: u32) -> usize {
        let start = self.line_starts()[self.line_of(offset)].min(offset);
        self.text[start as usize..offset as usize].encode_utf16().count()
    }

    /// Offset in UTF-16 units, which ESLint calls `range[0]`. A byte order mark does not count.
    pub fn utf16_offset(&self, offset: u32) -> usize {
        let start = self.line_starts()[0].min(offset);
        self.text[start as usize..offset as usize].encode_utf16().count()
    }

    /// Offset that lies `units` UTF-16 units after `offset`, or the end of the file.
    pub fn offset_after(&self, offset: u32, units: usize) -> u32 {
        let chars = self.text[offset as usize..].chars();
        offset + bytes_of_units(chars, units)
    }

    /// Offset that lies `units` UTF-16 units before `offset`, or the start of the file.
    pub fn offset_before(&self, offset: u32, units: usize) -> u32 {
        let chars = self.text[..offset as usize].chars().rev();
        offset - bytes_of_units(chars, units)
    }

    /// Whether no line break lies between two offsets.
    ///
    /// Scans only the text between them, because a rule that runs per node creates a new
    /// `SourceCode` each time and must not index every line of the file again.
    pub fn is_same_line(&self, a: u32, b: u32) -> bool {
        !self.text[a.min(b) as usize..a.max(b) as usize].contains(is_line_break)
    }

    /// Span of a zero-based line without its line break.
    pub fn line_span(&self, line: usize) -> Span {
        let starts = self.line_starts();
        let start = starts[line];
        let end = starts.get(line + 1).copied().unwrap_or_else(|| self.end());
        let text = &self.text[start as usize..end as usize];
        let trimmed = text.trim_end_matches(['\n', '\r', '\u{2028}', '\u{2029}']);
        #[expect(clippy::cast_possible_truncation, reason = "files are under 4 GiB")]
        Span::new(start, start + trimmed.len() as u32)
    }

    /// Each line without its break, as in ESLint's `SourceCode.lines`, with its start offset.
    ///
    /// The byte order mark is not part of the first line, because ESLint removes it.
    pub fn lines(&self) -> impl Iterator<Item = (u32, &'c str)> {
        (0..self.line_count()).map(|line| {
            let span = self.line_span(line);
            let text = self.text_of(span);
            match text.strip_prefix('\u{feff}') {
                Some(stripped) if line == 0 => (span.start + 3, stripped),
                _ => (span.start, text),
            }
        })
    }

    pub fn line_count(&self) -> usize {
        self.line_starts().len()
    }

    #[expect(clippy::cast_possible_truncation, reason = "files are under 4 GiB")]
    fn end(&self) -> u32 {
        self.text.len() as u32
    }
}

/// Counts the UTF-8 bytes that the next `units` UTF-16 units take.
fn bytes_of_units(chars: impl Iterator<Item = char>, units: usize) -> u32 {
    let mut left = units;
    let mut bytes = 0;
    for char in chars {
        if left == 0 {
            break;
        }
        left = left.saturating_sub(char.len_utf16());
        bytes += if char.is_ascii() { 1 } else { char.len_utf8() };
    }
    #[expect(clippy::cast_possible_truncation, reason = "files are under 4 GiB")]
    {
        bytes as u32
    }
}

/// Whether ESLint ends a line at this character.
pub fn is_line_break(char: char) -> bool {
    matches!(char, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// Number of lines that end in a piece of code.
pub fn count_line_breaks(text: &str) -> usize {
    text.chars().filter(|char| is_line_break(*char)).count() - text.matches("\r\n").count()
}

/// Matches `\s` in a JavaScript regular expression.
pub fn is_whitespace(char: char) -> bool {
    matches!(
        char,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}
