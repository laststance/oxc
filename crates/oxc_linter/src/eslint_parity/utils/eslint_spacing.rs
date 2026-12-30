//! Helpers that mirror ESLint's `astUtils`, for the token rules of the `eslint` plugin.

use oxc_ast::AstKind;
use oxc_parser::{Kind, Token};
use oxc_span::{GetSpan, Span};

use crate::{AstNode, context::LintContext, eslint_parity::SourceCode};

/// What ESLint calls `ecmaVersion: "latest"`, which is all that Oxc parses.
const LATEST_ECMA_VERSION: u64 = 2026;

/// Mirrors `context.languageOptions.ecmaVersion`, which is a year, or 3 or 5.
///
/// Oxlint has no parser version, so the rules assume the latest one. A config can still name an
/// older one in `settings.languageOptions.ecmaVersion`, and the parity cases use that.
pub fn ecma_version(ctx: &LintContext) -> u64 {
    let version = ctx
        .settings()
        .json
        .as_ref()
        .and_then(|settings| settings.get("languageOptions")?.get("ecmaVersion")?.as_u64());
    match version {
        // ESLint also takes the edition number, where 6 is ES2015
        Some(edition @ 6..=2014) => edition + 2009,
        Some(year) => year,
        None => LATEST_ECMA_VERSION,
    }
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
pub fn is_keyword(token: &Token, is_typescript: bool, ecma_version: u64) -> bool {
    match token.kind() {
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

/// Whether ESLint types the token `Punctuator`.
pub fn is_punctuator(token: &Token) -> bool {
    let kind = token.kind() as u8;
    (Kind::Colon as u8..=Kind::QuestionDot as u8).contains(&kind) || token.kind() == Kind::At
}

/// Mirrors `astUtils.canTokensBeAdjacent` for two tokens: whether no space has to separate them.
///
/// A fix that removes the space between two tokens asks this first.
pub fn can_tokens_be_adjacent(source_code: &SourceCode, left: &Token, right: &Token) -> bool {
    let is_number = |token: &Token| token.kind().is_number();
    let is_text = |token: &Token| {
        matches!(
            token.kind(),
            Kind::Str
                | Kind::NoSubstitutionTemplate
                | Kind::TemplateHead
                | Kind::TemplateMiddle
                | Kind::TemplateTail
        )
    };
    match (is_punctuator(left), is_punctuator(right)) {
        (true, true) => {
            let plus = |token: &Token| matches!(token.kind(), Kind::Plus | Kind::Plus2);
            let minus = |token: &Token| matches!(token.kind(), Kind::Minus | Kind::Minus2);
            !(plus(left) && plus(right) || minus(left) && minus(right))
        }
        // `//` would start a comment
        (true, false) if left.kind() == Kind::Slash => right.kind() != Kind::RegExp,
        (true, false) | (false, true) => true,
        (false, false) => {
            is_text(left)
                || is_text(right)
                || (!is_number(left)
                    && is_number(right)
                    && source_code.value(right).starts_with('.'))
                || right.kind() == Kind::PrivateIdentifier
        }
    }
}

/// Where a destructuring pattern ends in ESTree, which counts the type annotation as part of it.
///
/// Oxc keeps the annotation on the declarator or parameter around the pattern. Rules that read the
/// last token of a pattern need the ESTree end.
pub fn pattern_end(node: &AstNode, ctx: &LintContext) -> u32 {
    let span = node.kind().span();
    let annotation = match ctx.nodes().parent_kind(node.id()) {
        AstKind::VariableDeclarator(declarator) if declarator.id.span() == span => {
            declarator.type_annotation.as_ref()
        }
        AstKind::FormalParameter(param) if param.pattern.span() == span => {
            param.type_annotation.as_ref()
        }
        AstKind::CatchParameter(param) if param.pattern.span() == span => {
            param.type_annotation.as_ref()
        }
        _ => None,
    };
    annotation.map_or(span.end, |annotation| annotation.span.end)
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
