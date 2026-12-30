//! Helpers that mirror ESLint's `astUtils`, for the token rules of the `eslint` plugin.

use oxc_parser::{Kind, Token};

use crate::eslint_parity::SourceCode;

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

/// Mirrors `astUtils.isSemicolonToken`.
pub fn is_semicolon(token: &Token) -> bool {
    token.kind() == Kind::Semicolon
}

/// Mirrors `astUtils.isClosingBraceToken`. A template part that starts with `}` is not one.
pub fn is_closing_brace(token: &Token) -> bool {
    token.kind() == Kind::RCurly
}
