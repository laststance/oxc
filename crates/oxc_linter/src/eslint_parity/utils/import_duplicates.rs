//! Parts that both versions of `no-duplicates` share.

use oxc_ast::ast::{ImportDeclaration, ImportDeclarationSpecifier};
use oxc_parser::{Kind, Token};
use oxc_span::Span;

use crate::eslint_parity::SourceCode;

use super::{import_edits::Edits, import_file::ImportContext, import_resolve::Resolved};

/// The file that an import path leads to, or the path itself if there is none.
///
/// @param `considers_query` - Whether `./a?b` and `./a?c` are two modules.
pub fn module_key(specifier: &str, considers_query: bool, imports: &ImportContext) -> String {
    let (path, query) = match specifier.split_once('?') {
        Some((path, query))
            if considers_query && !query.contains(['\n', '\r', '\u{2028}', '\u{2029}']) =>
        {
            (path, Some(query))
        }
        _ => (specifier, None),
    };
    let resolved = match imports.resolve(path) {
        Resolved::Path(real) => real.to_string(),
        _ => path.to_string(),
    };
    query.map_or(resolved.clone(), |query| format!("{resolved}?{query}"))
}

/// The first `{` and the first `}` of a statement.
///
/// @param `end` - Where to stop. One original does not stop before `with { … }`.
pub fn braces(statement: Span, end: u32, source_code: &SourceCode) -> (Option<Span>, Option<Span>) {
    let tokens = source_code.tokens_in(statement);
    let find = |kind: Kind| {
        tokens.iter().find(|token| token.kind() == kind && token.start() < end).map(Token::span)
    };
    (find(Kind::LCurly), find(Kind::RCurly))
}

/// Whether a comment stands next to a statement, or in it outside of the braces.
///
/// A fix would lose it, or leave it behind.
pub fn has_problematic_comments(statement: Span, end: u32, source_code: &SourceCode) -> bool {
    let line_of = |offset: u32| source_code.line_of(offset);
    let is_close = |comment: Span| line_of(comment.end) + 1 >= line_of(statement.start);
    let before = source_code.comments_before(statement.start).iter().map(|comment| comment.span);
    let hashbang =
        source_code.hashbang().filter(|_| source_code.token_before(statement.start).is_none());
    if before.chain(hashbang).any(is_close) {
        return true;
    }
    let is_on_line = |start: u32| line_of(start) == line_of(statement.end);
    if source_code.comments_after(statement.end).iter().any(|it| is_on_line(it.span.start)) {
        return true;
    }
    let skipped = match braces(statement, end, source_code) {
        (Some(open), Some(close)) => Some(Span::new(open.end, close.start)),
        _ => None,
    };
    // The comments in front of `}` count as well as those between the names, so all of them do not
    source_code
        .comments_in(statement)
        .iter()
        .any(|comment| skipped.is_none_or(|names| !names.contains_inclusive(comment.span)))
}

/// Removes a statement, and the line that it stood on.
pub fn remove_statement(statement: Span, source_code: &SourceCode, edits: &mut Edits) {
    edits.remove(statement);
    if source_code.text()[statement.end as usize..].starts_with('\n') {
        edits.remove(Span::new(statement.end, statement.end + 1));
    }
}

/// Specifiers of an import, which are none in `import "a"`.
pub fn specifiers_of<'n, 'a>(
    import: &'n ImportDeclaration<'a>,
) -> &'n [ImportDeclarationSpecifier<'a>] {
    import.specifiers.as_ref().map_or(&[], |specifiers| specifiers.as_slice())
}

pub fn default_name<'n>(import: &'n ImportDeclaration<'_>) -> Option<&'n str> {
    specifiers_of(import).iter().find_map(|specifier| match specifier {
        ImportDeclarationSpecifier::ImportDefaultSpecifier(it) => Some(it.local.name.as_str()),
        _ => None,
    })
}

/// Whether the import has names in braces.
pub fn has_names(import: &ImportDeclaration) -> bool {
    specifiers_of(import)
        .iter()
        .any(|specifier| matches!(specifier, ImportDeclarationSpecifier::ImportSpecifier(_)))
}

pub fn has_namespace(import: &ImportDeclaration) -> bool {
    specifiers_of(import)
        .iter()
        .any(|it| matches!(it, ImportDeclarationSpecifier::ImportNamespaceSpecifier(_)))
}

/// Whether one of the names in braces has its own `type`.
pub fn has_inline_type(import: &ImportDeclaration) -> bool {
    specifiers_of(import).iter().any(|specifier| {
        matches!(specifier, ImportDeclarationSpecifier::ImportSpecifier(it)
            if it.import_kind.is_type())
    })
}
