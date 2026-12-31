//! Parts that rules of `eslint-plugin-import` and `eslint-plugin-import-x` share.

use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::ast::PropertyKey;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::context::LintContext;

use super::{
    super::source_code::{is_line_break, is_whitespace},
    minimatch::{GlobOptions, Minimatch},
    scope_manager::{Definition, DefinitionKind, Scope, ScopeKind, VariableIndex, language_option},
};

/// Which original a shared rule follows.
///
/// `eslint-plugin-import-x` is a fork of `eslint-plugin-import`. Most rules have one body in
/// `rules/import/`, and `rules/import_x/` calls it with `ImportX`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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
        Self { dot, nocomment, nonegate, match_base, ..Self::default() }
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

/// Range of the whole program, as the parser of the original gives it.
///
/// `eslint-plugin-import` needs ESLint 9. Its own parser starts a program at the first statement and
/// ends it with the last one, and the TypeScript parser takes the whole file. Babel starts it in the
/// line of the first statement, at its first column, and ends it with the file, or before the comments
/// at the end.
pub fn program_span(ctx: &LintContext, original: Original) -> Span {
    let program = ctx.nodes().program();
    let is_babel = language_option(ctx, "/parser")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|parser| parser.contains("babel"));
    if !is_babel && (original == Original::ImportX || ctx.source_type().is_typescript()) {
        return program.span;
    }
    let directives = program.directives.iter().map(|directive| directive.span);
    let mut statements = directives.chain(program.body.iter().map(GetSpan::span));
    let Some(first) = statements.next() else { return program.span };
    let last = statements.last().unwrap_or(first);
    let ends_with_comment =
        program.comments.last().is_some_and(|comment| comment.span.start >= last.end);
    if !is_babel {
        return Span::new(first.start, last.end);
    }
    let before = &program.source_text[..first.start as usize];
    let line = before
        .rfind(is_line_break)
        .map_or(0, |at| at + before[at..].chars().next().map_or(0, char::len_utf8));
    let end = if ends_with_comment { last.end } else { program.span.end };
    Span::new(u32::try_from(line).unwrap_or(first.start), end)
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

/// Name and range of a key, if ESTree has an identifier there. That includes `[key]`.
pub fn key_identifier<'k>(key: &'k PropertyKey<'_>) -> Option<(&'k str, Span)> {
    match key {
        PropertyKey::StaticIdentifier(name) => Some((name.name.as_str(), name.span)),
        PropertyKey::Identifier(name) => Some((name.name.as_str(), name.span)),
        _ => None,
    }
}
