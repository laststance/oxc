//! Helpers that mirror ESLint's `astUtils`, shared by the rules about spacing and blocks.

use oxc_span::Span;

use crate::eslint_parity::SourceCode;

/// Whether `right` starts on the line where `left` ends, `astUtils.isTokenOnSameLine`.
///
/// Spacing rules call it to leave line breaks to other rules.
///
/// @param left - Span of the earlier token, comment or node.
/// @param right - Span of the later token, comment or node.
pub fn is_token_on_same_line(source_code: &SourceCode<'_>, left: Span, right: Span) -> bool {
    source_code.is_same_line(left.end, right.start)
}
