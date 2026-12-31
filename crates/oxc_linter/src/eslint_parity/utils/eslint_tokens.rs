//! Tokens as ESLint's `astUtils` sees them, for the `eslint` rules about spacing and line breaks.

use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::ast::{Statement, SwitchCase};
use oxc_diagnostics::OxcDiagnostic;
use oxc_parser::{Kind, Token};
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::{SourceCode, source_code::is_whitespace},
};

/// Whether `right` starts on the line where `left` ends, `astUtils.isTokenOnSameLine`.
///
/// Spacing rules call it to leave line breaks to other rules.
///
/// @param left - Span of the earlier token, comment or node.
/// @param right - Span of the later token, comment or node.
pub fn is_token_on_same_line(source_code: &SourceCode<'_>, left: Span, right: Span) -> bool {
    source_code.is_same_line(left.end, right.start)
}

/// The offset one column after `offset`, or the start of the next line at the end of a line.
///
/// Mirrors `astUtils.getNextLocation`. Rules that report a missing token use it as the end of
/// the report. Returns `offset` at the end of the file, where ESLint gives no end at all.
pub fn next_location(source_code: &SourceCode, offset: u32) -> u32 {
    let line = source_code.line_of(offset);
    let line_end = source_code.line_span(line).end;
    if offset < line_end {
        let next = source_code.text()[offset as usize..].chars().next();
        #[expect(clippy::cast_possible_truncation, reason = "one char is at most 4 bytes")]
        return offset + next.map_or(0, |char| char.len_utf8() as u32);
    }
    source_code.line_starts().get(line + 1).copied().unwrap_or(offset)
}

/// Mirrors `token.value` for a neighbor that may be a comment. A comment's value has no marks.
///
/// Rules that compare the value of `tokensAndComments` neighbors need it, quirks included.
pub fn token_or_comment_value<'c>(source_code: &SourceCode<'c>, span: Span) -> &'c str {
    let text = source_code.text_of(span);
    if let Some(comment) = text.strip_prefix("//").or_else(|| text.strip_prefix("#!")) {
        return comment;
    }
    text.strip_prefix("/*").and_then(|comment| comment.strip_suffix("*/")).unwrap_or(text)
}

/// The `:` that ends the label of a `case` or `default`, `astUtils.getSwitchCaseColonToken`.
///
/// Rules that treat case blocks call it to tell this colon from any other.
pub fn switch_case_colon<'c>(
    source_code: &SourceCode<'c>,
    case: &SwitchCase<'_>,
) -> Option<&'c Token> {
    match &case.test {
        // The test can hold colons of its own, for example in `a ? b : c`
        Some(test) => source_code.token_after_of(test.span().end, Kind::Colon),
        None => source_code.tokens_in(case.span).get(1),
    }
}

/// Whether `(` comes right before the node and `)` right after it, `astUtils.isParenthesised`.
///
/// Any parentheses count, also the ones of a call or an `if`.
///
/// @param span - Span of the node without its own parentheses.
pub fn is_parenthesised(source_code: &SourceCode<'_>, span: Span) -> bool {
    source_code.token_before(span.start).is_some_and(|token| token.kind() == Kind::LParen)
        && source_code.token_after(span.end).is_some_and(|token| token.kind() == Kind::RParen)
}

/// Mirrors `astUtils.isSemicolonToken`.
pub fn is_semicolon(token: &Token) -> bool {
    token.kind() == Kind::Semicolon
}

/// Mirrors `astUtils.isClosingBraceToken`. A template part that starts with `}` is not one.
pub fn is_closing_brace(token: &Token) -> bool {
    token.kind() == Kind::RCurly
}

/// Mirrors ESLint's `token.type === "Keyword"`, which `astUtils.isKeywordToken` also reads.
///
/// espree and the TypeScript parser do not agree on the reserved words.
pub fn is_keyword(kind: Kind, is_typescript: bool, ecma_version: u64) -> bool {
    match kind {
        Kind::Break
        | Kind::Case
        | Kind::Catch
        | Kind::Class
        | Kind::Const
        | Kind::Continue
        | Kind::Debugger
        | Kind::Default
        | Kind::Delete
        | Kind::Do
        | Kind::Else
        | Kind::Export
        | Kind::Extends
        | Kind::Finally
        | Kind::For
        | Kind::Function
        | Kind::If
        | Kind::Import
        | Kind::In
        | Kind::Instanceof
        | Kind::New
        | Kind::Return
        | Kind::Static
        | Kind::Super
        | Kind::Switch
        | Kind::This
        | Kind::Throw
        | Kind::Try
        | Kind::Typeof
        | Kind::Var
        | Kind::Void
        | Kind::While
        | Kind::With => true,
        Kind::Let | Kind::Yield => is_typescript || ecma_version > 5,
        Kind::Enum
        | Kind::Implements
        | Kind::Interface
        | Kind::Package
        | Kind::Private
        | Kind::Protected
        | Kind::Public => is_typescript,
        _ => false,
    }
}

/// Mirrors `token.type === "Keyword"` for a token that looks like a keyword and is a name, as in `a.if`
/// or `class let {}`.
///
/// typescript-eslint calls it `Identifier`. So does espree, except for three words.
pub fn is_keyword_as_name(kind: Kind, is_typescript: bool, ecma_version: u64) -> bool {
    matches!(kind, Kind::Static | Kind::Let | Kind::Yield)
        && !is_typescript
        && is_keyword(kind, is_typescript, ecma_version)
}

/// Whether ESLint types the token `Punctuator`.
pub fn is_punctuator(kind: Kind) -> bool {
    (Kind::Colon as u8..=Kind::QuestionDot as u8).contains(&(kind as u8)) || kind == Kind::At
}

/// Whether the token is a part of a template literal, `Template` in espree.
pub fn is_template(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::NoSubstitutionTemplate
            | Kind::TemplateHead
            | Kind::TemplateMiddle
            | Kind::TemplateTail
    )
}

/// Whether two tokens can touch without changing their meaning, `astUtils.canTokensBeAdjacent`.
///
/// Fixes call it before they join two tokens.
///
/// @param right - Kind of the token on the right, or `None` for a comment.
/// @param right_text - Text of the token on the right. A number can start with a `.`.
pub fn can_tokens_be_adjacent(left: Kind, right: Option<Kind>, right_text: &str) -> bool {
    let is_text = |kind: Kind| kind == Kind::Str || is_template(kind);
    let Some(right) = right else {
        // `//` would start another comment
        return left != Kind::Slash;
    };
    match (is_punctuator(left), is_punctuator(right)) {
        (true, true) => {
            let plus = |kind: Kind| matches!(kind, Kind::Plus | Kind::Plus2);
            let minus = |kind: Kind| matches!(kind, Kind::Minus | Kind::Minus2);
            !(plus(left) && plus(right) || minus(left) && minus(right))
        }
        // `//` would start a comment
        (true, false) if left == Kind::Slash => right != Kind::RegExp,
        (true, false) | (false, true) => true,
        (false, false) => {
            is_text(left)
                || is_text(right)
                // Of these, only a number starts with a `.`
                || right_text.starts_with('.')
                || right == Kind::PrivateIdentifier
        }
    }
}

/// Whether the source text of a number is a plain integer, `astUtils.isDecimalInteger`.
///
/// Fixes call it, because a `.` right after such a number reads as a decimal point.
pub fn is_decimal_integer(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    match bytes {
        [b'0'] => true,
        // `08` and `019` are decimal, `07` is octal
        [b'0', rest @ ..] => {
            rest.iter().all(u8::is_ascii_digit) && rest.iter().any(|digit| *digit >= b'8')
        }
        [b'1'..=b'9', rest @ ..] => {
            // Digits, with single `_` between them
            let mut after_separator = false;
            rest.iter().all(|byte| {
                let is_fine = byte.is_ascii_digit() || (*byte == b'_' && !after_separator);
                after_separator = *byte == b'_';
                is_fine
            }) && !after_separator
        }
        _ => false,
    }
}

/// The sides of a `*` that want a space, for the two star spacing rules.
#[derive(Debug, Clone, Copy)]
pub struct Sides {
    pub before: bool,
    pub after: bool,
}

impl Sides {
    /// Replaces the sides that a config sets.
    pub fn with(self, before: Option<bool>, after: Option<bool>) -> Self {
        Self { before: before.unwrap_or(self.before), after: after.unwrap_or(self.after) }
    }
}

/// The named styles that both star spacing rules accept.
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum StarPreset {
    Before,
    After,
    Both,
    Neither,
}

impl StarPreset {
    /// The sides that the name stands for. Both star spacing rules call it for a string option.
    pub fn sides(self) -> Sides {
        let (before, after) = match self {
            Self::Before => (true, false),
            Self::After => (false, true),
            Self::Both => (true, true),
            Self::Neither => (false, false),
        };
        Sides { before, after }
    }
}

/// Reports an unwanted line break. The fix gives up if a comment sits in it.
///
/// `brace-style` and `nonblock-statement-body-position` call it.
///
/// @param `gap` - From the end of the token before the line break to the start of the one behind it.
pub fn join_lines(
    message: &'static str,
    label: Span,
    gap: Span,
    source_code: &SourceCode<'_>,
    ctx: &LintContext<'_>,
) {
    let diagnostic = OxcDiagnostic::warn(message).with_label(label);
    if source_code.text_of(gap).chars().all(is_whitespace) {
        ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(gap, " "));
    } else {
        ctx.diagnostic(diagnostic);
    }
}

/// Span of a node with all parentheses around it, for `astUtils.getParenthesisedText`.
///
/// Fixes call it to copy an expression as the author wrote it. Any parentheses count, also the ones
/// of a call.
///
/// @param span - Span of the node without its own parentheses.
pub fn parenthesised_span(source_code: &SourceCode<'_>, mut span: Span) -> Span {
    while let Some(open) = source_code.token_before(span.start)
        && open.kind() == Kind::LParen
        && let Some(close) = source_code.token_after(span.end)
        && close.kind() == Kind::RParen
    {
        span = Span::new(open.start(), close.end());
    }
    span
}

/// Whether an `else` behind the statement would belong to an `if` inside of it.
///
/// `curly` and `no-lonely-if` call it before they ask to remove the braces of a block.
pub fn has_unsafe_if(statement: &Statement) -> bool {
    match statement {
        Statement::IfStatement(statement) => {
            statement.alternate.as_ref().is_none_or(|alternate| has_unsafe_if(alternate))
        }
        Statement::ForStatement(statement) => has_unsafe_if(&statement.body),
        Statement::ForInStatement(statement) => has_unsafe_if(&statement.body),
        Statement::ForOfStatement(statement) => has_unsafe_if(&statement.body),
        Statement::LabeledStatement(statement) => has_unsafe_if(&statement.body),
        Statement::WithStatement(statement) => has_unsafe_if(&statement.body),
        Statement::WhileStatement(statement) => has_unsafe_if(&statement.body),
        _ => false,
    }
}
