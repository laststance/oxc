//! Helpers that mirror ESLint's `astUtils`, shared by the rules about spacing and blocks.

use oxc_ast::ast::SwitchCase;
use oxc_parser::{Kind, Token};
use oxc_span::{GetSpan, Span};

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

/// Whether the espree tokenizer calls this a `Keyword`, `astUtils.isKeywordToken`.
///
/// `true`, `false`, `null` and names such as `async` or `await` are not keywords there.
pub fn is_keyword_token(kind: Kind) -> bool {
    matches!(
        kind,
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
            | Kind::Let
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
            | Kind::With
            | Kind::Yield
    )
}
