//! Parts that rules of `eslint-plugin-import` and `eslint-plugin-import-x` share.

use std::cmp::Ordering;

use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::ast::PropertyKey;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::context::LintContext;

use super::{
    super::source_code::is_whitespace,
    minimatch::{GlobOptions, Minimatch},
    scope_manager::{Definition, DefinitionKind, Scope, ScopeKind, VariableIndex},
};

/// Which original a shared rule follows.
///
/// `eslint-plugin-import-x` is a fork of `eslint-plugin-import`. Most rules have one body in
/// `rules/import/`, and `rules/import_x/` calls it with `ImportX`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Original {
    Import,
    ImportX,
}

impl Original {
    /// What the names of its settings start with, as in `import-x/extensions`.
    pub fn settings_prefix(self) -> &'static str {
        match self {
            Self::Import => "import",
            Self::ImportX => "import-x",
        }
    }

    /// Compiles a glob with the version of `minimatch` that the original uses.
    pub fn glob(self, pattern: &str, options: GlobOptions) -> Minimatch {
        match self {
            Self::Import => Minimatch::version_3(pattern, options),
            Self::ImportX => Minimatch::version_11(pattern, options),
        }
    }
}

/// Options of `minimatch` that a user can write in the config of a rule.
#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default)]
#[expect(clippy::struct_excessive_bools, reason = "the package has these options")]
pub struct PatternOptions {
    dot: bool,
    nocomment: bool,
    nonegate: bool,
    #[serde(rename = "matchBase")]
    match_base: bool,
}

impl From<PatternOptions> for GlobOptions {
    fn from(options: PatternOptions) -> Self {
        let PatternOptions { dot, nocomment, nonegate, match_base } = options;
        Self { dot, nocomment, nonegate, match_base }
    }
}

/// Whether JavaScript trims this character.
pub fn is_space(char: char) -> bool {
    is_whitespace(char)
}

/// `String.prototype.trim`, which also removes a byte order mark.
pub fn trim(text: &str) -> &str {
    text.trim_matches(is_whitespace)
}

/// `JSON.stringify` of a text. Fixes write import paths with it, so they get double quotes.
pub fn json_string(text: &str) -> String {
    serde_json::Value::from(text).to_string()
}

/// Port of the npm package `is-glob`: whether a text has the form of a glob pattern.
pub fn is_glob(text: &str) -> bool {
    has_extglob(text) || has_glob_syntax(text.as_bytes())
}

/// Whether the text holds a list such as `@(a|b)` or `!(a)`.
fn has_extglob(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            // An escaped character has no meaning
            b'\\' => index += 2,
            b'@' | b'?' | b'!' | b'+' | b'*' if bytes.get(index + 1) == Some(&b'(') => {
                let line = text[index + 2..].split(['\n', '\r']).next().unwrap_or_default();
                if line.contains(')') {
                    return true;
                }
                index += 1;
            }
            _ => index += 1,
        }
    }
    false
}

fn has_glob_syntax(text: &[u8]) -> bool {
    if text.first() == Some(&b'!') {
        return true;
    }
    let find = |byte: u8, from: usize| -> Option<usize> {
        text.get(from..)?.iter().position(|other| *other == byte).map(|at| at + from)
    };
    // A backslash in front of the closing character turns the whole group into text
    let has_backslash = |from: usize, to: usize| find(b'\\', from).is_some_and(|at| at <= to);
    let mut index = 0;
    while index < text.len() {
        let (byte, next) = (text[index], text.get(index + 1).copied());
        let closes = |open: u8, close: u8| {
            byte == open
                && next != Some(close)
                && find(close, index).is_some_and(|end| end > index && !has_backslash(index, end))
        };
        if byte == b'*'
            || (next == Some(b'?') && matches!(byte, b']' | b'.' | b'+' | b')'))
            || closes(b'[', b']')
            || closes(b'{', b'}')
        {
            return true;
        }
        if byte == b'(' && next == Some(b'?') {
            let kind = text.get(index + 2).copied();
            let is_group = matches!(kind, Some(b':' | b'!' | b'='))
                && text.get(index + 3).is_some_and(|byte| *byte != b')');
            if is_group && find(b')', index).is_some_and(|end| !has_backslash(index, end)) {
                return true;
            }
        }
        if byte == b'('
            && next != Some(b'|')
            && let Some(pipe) = find(b'|', index)
            && text.get(pipe + 1) != Some(&b')')
            && find(b')', pipe).is_some_and(|end| !has_backslash(pipe, end))
        {
            return true;
        }
        if byte == b'\\' {
            index += 2;
            let close = match next {
                Some(b'{') => Some(b'}'),
                Some(b'(') => Some(b')'),
                Some(b'[') => Some(b']'),
                _ => None,
            };
            if let Some(end) = close.and_then(|close| find(close, index)) {
                index = end + 1;
            }
            if text.get(index) == Some(&b'!') {
                return true;
            }
        } else {
            index += 1;
        }
    }
    false
}

/// Range of the whole program, as the parser of the original gives it.
///
/// `eslint-plugin-import` needs ESLint 9. Its own parser starts a program at the first statement and
/// ends it with the last one, and the TypeScript parser takes the whole file.
pub fn program_span(ctx: &LintContext, original: Original) -> Span {
    let program = ctx.nodes().program();
    if original == Original::ImportX || ctx.source_type().is_typescript() {
        return program.span;
    }
    let directives = program.directives.iter().map(|directive| directive.span);
    let mut statements = directives.chain(program.body.iter().map(GetSpan::span));
    let Some(first) = statements.next() else { return program.span };
    Span::new(first.start, statements.last().unwrap_or(first).end)
}

/// The scope that declares what a name means at a node, as `eslint-module-utils` looks it up.
///
/// It only finds names that the innermost scope around the node mentions.
///
/// @returns `None` for a name that no scope declares.
pub fn declared_scope(ctx: &LintContext<'_>, name: &str, node: NodeId) -> Option<ScopeKind> {
    let manager = ctx.scope_manager();
    let scope = &manager.scopes[manager.scope_of(node, ctx)];
    let reference = scope
        .references
        .iter()
        .map(|reference| &manager.references[*reference])
        .find(|reference| reference.identifier.name == name)?;
    Some(manager.scopes[manager.variables[reference.resolved?].scope].kind)
}

/// The variable that an identifier refers to, as `eslint-plugin-import-x` looks it up.
pub fn declared_variable(ctx: &LintContext<'_>, identifier: NodeId) -> Option<VariableIndex> {
    let manager = ctx.scope_manager();
    let mut scope = Some(manager.scope_of(identifier, ctx));
    while let Some(current) = scope {
        let reference = manager.scopes[current]
            .references
            .iter()
            .map(|reference| &manager.references[*reference])
            .find(|reference| reference.identifier.node == identifier);
        if let Some(reference) = reference {
            return reference.resolved;
        }
        // A reference in a decorator belongs to a scope further out
        scope = manager.scopes[current].upper;
    }
    None
}

/// The kind of the scope that declares what a tag name such as `Foo` in `<Foo />` means.
///
/// Not every parser records such a name as a reference, so the original looks the name up.
pub fn declared_scope_of_tag(ctx: &LintContext<'_>, name: &str, node: NodeId) -> Option<ScopeKind> {
    let manager = ctx.scope_manager();
    let start = ctx.nodes().get_node(node).span().start;
    let mut scope = Some(manager.scope_of(node, ctx));
    while let Some(current) = scope {
        let Scope { kind, upper, body_start, .. } = &manager.scopes[current];
        // A default value of a parameter does not see what the body declares
        let is_in_parameters = start < *body_start;
        let declares = |definition: &Definition| {
            definition.kind != DefinitionKind::Type
                && !(is_in_parameters && definition.name.start >= *body_start)
        };
        if let Some(variable) = manager.variable_in(current, name)
            && manager.variables[variable].defs.iter().any(declares)
        {
            return Some(*kind);
        }
        scope = *upper;
    }
    None
}

/// Compares two texts the way `<` does in JavaScript, by UTF-16 units.
pub fn compare_text(a: &str, b: &str) -> Ordering {
    if a.is_ascii() || b.is_ascii() { a.cmp(b) } else { a.encode_utf16().cmp(b.encode_utf16()) }
}

/// `String.prototype.localeCompare` for ASCII, in the order that Node.js uses for English.
///
/// It looks at the letters first, and at capital letters only if all else is the same. Other
/// characters come after the letters.
pub fn compare_locale(a: &str, b: &str) -> Ordering {
    const SIGNS: &str = " _-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$";
    let rank = |char: char| match SIGNS.find(char) {
        Some(at) => at,
        None => SIGNS.len() + char.to_ascii_lowercase() as usize,
    };
    // A small letter comes before the same letter as a capital
    let case = |char: char| char.is_ascii_uppercase();
    a.chars()
        .map(rank)
        .cmp(b.chars().map(rank))
        .then_with(|| a.chars().map(case).cmp(b.chars().map(case)))
}

/// `Array.prototype.sort` as V8 runs it on short lists.
///
/// Some originals compare in a way that is no real order, for which `sort_by` could panic. The
/// result then depends on which items get compared, so this follows the same steps.
pub fn sort_like_v8<T>(items: &mut [T], compare: impl Fn(&T, &T) -> Ordering) {
    if items.len() < 2 {
        return;
    }
    // It keeps the part at the start that is in order already
    let is_descending = compare(&items[1], &items[0]) == Ordering::Less;
    let mut run = 2;
    while run < items.len()
        && (compare(&items[run], &items[run - 1]) == Ordering::Less) == is_descending
    {
        run += 1;
    }
    if is_descending {
        items[..run].reverse();
    }
    for index in run..items.len() {
        let (mut left, mut right) = (0, index);
        while left < right {
            let middle = left + (right - left) / 2;
            if compare(&items[index], &items[middle]) == Ordering::Less {
                right = middle;
            } else {
                left = middle + 1;
            }
        }
        items[left..=index].rotate_right(1);
    }
}

/// Name and range of a key, if ESTree has an identifier there. That includes `[key]`.
pub fn key_identifier<'k>(key: &'k PropertyKey<'_>) -> Option<(&'k str, Span)> {
    match key {
        PropertyKey::StaticIdentifier(name) => Some((name.name.as_str(), name.span)),
        PropertyKey::Identifier(name) => Some((name.name.as_str(), name.span)),
        _ => None,
    }
}
