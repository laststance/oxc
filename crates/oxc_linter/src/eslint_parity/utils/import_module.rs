//! Reads the files that a linted file imports, for the import rules.
//!
//! The originals parse an imported file with ESLint's parser and keep what it exports. Each of the
//! two has its own view of that: `import_export_map.rs` and `import_module_info.rs`.

use std::{
    fs,
    sync::{Arc, OnceLock},
    time::SystemTime,
};

use cow_utils::CowUtils;
use indexmap::IndexMap;
use papaya::HashMap;
use rustc_hash::{FxBuildHasher, FxHashSet};

use oxc_allocator::Allocator;
use oxc_ast::{
    Comment,
    ast::{
        BindingIdentifier, BindingPattern, Class, Declaration, ExportDeclaration,
        ExportDefaultDeclaration, ExportDefaultDeclarationKind, ExportFromDeclaration,
        ExportSpecifier, ImportExpression, ModuleExportName, Program,
    },
};
use oxc_ast_visit::{Visit, walk, walk::walk_import_expression};
use oxc_diagnostics::{LabeledSpan, OxcDiagnostic};
use oxc_parser::Source;
use oxc_span::{SourceType, Span};
use oxc_type_aware::first_syntax_error;

use super::{
    import::Original,
    import_babel,
    import_doc::{DocTag, tags_of, tomdoc_tag},
    import_file::ImportContext,
    import_resolve::Resolved,
    import_settings::ImportSettings,
    js_text::js_text,
    node_path,
};
use crate::eslint_parity::is_accepted_by_typescript_eslint;

/// A `Map` of JavaScript, which keeps the order of its keys.
pub type OrderedMap<T> = IndexMap<String, T, FxBuildHasher>;

/// An error of the parser, with the place that the original gives for it.
#[derive(Debug, Clone)]
pub struct ParseError {
    message: String,
    line: usize,
    column: usize,
}

impl ParseError {
    /// The report for an import of a file with an error.
    pub fn describe(&self, specifier: &str) -> String {
        let Self { message, line, column } = self;
        format!("Parse errors in imported module '{specifier}': {message} ({line}:{column})")
    }

    /// @param path - The TypeScript parser reads a file by its extension.
    fn new(diagnostics: &[OxcDiagnostic], path: &str, text: &str, is_typescript: bool) -> Self {
        let first = diagnostics.first();
        let label = first.and_then(|it| {
            // Of two exports with one name, the second one is wrong
            let is_second = it.message.starts_with("Duplicated export")
                || it.message == "A module cannot have multiple default exports.";
            if is_second { it.labels.last() } else { it.labels.first() }
        });
        let offset = (label.map_or(0, LabeledSpan::offset) as usize).min(text.len());
        let message = first.map_or("", |diagnostic| diagnostic.message.as_ref());
        let (message, offset) = if is_typescript {
            first_syntax_error(path, text).map_or_else(
                || typescript_eslint_error(message, text, offset),
                |error| (error.message, error.start),
            )
        } else if let Some(offset) = early_return(&text[..offset]) {
            (OUTER_RETURN.to_string(), offset)
        } else {
            let end = offset + label.map_or(0, LabeledSpan::len) as usize;
            espree_error(message, text, offset, end.min(text.len()))
        };
        Self::at(message, text, offset, is_typescript)
    }

    fn at(message: String, text: &str, offset: usize, is_typescript: bool) -> Self {
        let before = &text[..offset];
        let line_start = before.rfind('\n').map_or(0, |at| at + 1);
        let column = before[line_start..].encode_utf16().count();
        Self {
            message,
            line: before.matches('\n').count() + 1,
            // The TypeScript parser counts columns from 0
            column: if is_typescript { column } else { column + 1 },
        }
    }
}

const OUTER_RETURN: &str = "'return' outside of function";

/// Whether an error is about a `return` outside of a function, which TypeScript and Babel accept.
fn is_outer_return(error: &OxcDiagnostic) -> bool {
    error.message.starts_with("A 'return' statement can only be used")
}

/// Whether an error is about `?a`, which is a type in Flow.
fn is_type_of_flow(error: &OxcDiagnostic) -> bool {
    error.code.number.as_deref() == Some("8020")
}

/// Goes to the next token.
fn skip_spaces(text: &str, offset: usize) -> usize {
    let rest = &text[offset..];
    offset + rest.len() - rest.trim_start_matches(super::import::is_space).len()
}

/// Words of TypeScript that ESLint's own parser reads as reserved ones.
const RESERVED: [&str; 2] = ["enum", "interface"];

/// Message and place that ESLint's own parser has for an error of Oxc. The originals name the token.
fn espree_error(message: &str, text: &str, offset: usize, end: usize) -> (String, usize) {
    let unexpected = |offset: usize| {
        // It does not know this character at all, and Oxc reads a decorator
        let before = text[..offset].trim_end().trim_end_matches('@');
        if text[before.len()..].starts_with('@') {
            return ("Unexpected character '@'".to_string(), before.len());
        }
        // Where a value can start, `<` starts an element. The next one is wrong, as in a conflict marker
        let offset = offset + usize::from(text[offset..].starts_with("<<"));
        let word = token_at(&text[offset..]);
        let message = match word {
            "" => "Unexpected token".to_string(),
            "@" => "Unexpected character '@'".to_string(),
            word if RESERVED.contains(&word) => format!("The keyword '{word}' is reserved"),
            word => format!("Unexpected token {word}"),
        };
        (message, offset)
    };
    let offset = if message.starts_with("Expected a semicolon") {
        skip_spaces(text, offset)
    } else {
        offset
    };
    if ["Expected a semicolon", "Unexpected token", "Expected `", "Encountered diff marker"]
        .iter()
        .any(|start| message.starts_with(start))
    {
        // `interface A` already fails at the first word
        let before = text[..offset].trim_end();
        let word = before.rsplit(|char: char| !char.is_ascii_alphabetic()).next();
        let word = word.filter(|word| RESERVED.contains(word));
        return unexpected(word.map_or(offset, |word| before.len() - word.len()));
    }
    if message.starts_with("A 'return' statement can only be used") {
        return (OUTER_RETURN.to_string(), offset);
    }
    if message.starts_with("Missing initializer in destructuring") {
        return ("Complex binding patterns require an initialization value".to_string(), end);
    }
    if message.starts_with("Missing initializer") {
        return (message.to_string(), end);
    }
    if message == "Unterminated string" {
        return if text[offset..].starts_with('`') {
            ("Unterminated template".to_string(), offset + 1)
        } else {
            ("Unterminated string constant".to_string(), offset)
        };
    }
    if let Some(name) = message.strip_prefix("Duplicated export ") {
        return (format!("Duplicate export {name}"), offset);
    }
    if message == "A module cannot have multiple default exports." {
        return ("Duplicate export 'default'".to_string(), offset);
    }
    if message == "Cannot assign to this expression" {
        return ("Assigning to rvalue".to_string(), offset);
    }
    if message == "Empty parenthesized expression" {
        return unexpected(skip_spaces(text, offset + 1));
    }
    if message.ends_with("declaration can only be used at the top level of a module") {
        return ("'import' and 'export' may only appear at the top level".to_string(), offset);
    }
    if matches!(
        message,
        "Expected function name" | "'export' modifier already seen." | "Invalid class declaration"
    ) {
        return unexpected(offset);
    }
    if message.starts_with("'import ... =' can only be used") {
        if text[..offset].trim_end().ends_with("export") {
            return unexpected(offset);
        }
        let sign = text[offset..].find('=').map_or(offset, |at| offset + at);
        return unexpected(sign);
    }
    (message.to_string(), offset)
}

const NAMELESS_CLASS: &str = "A class declaration without the 'default' modifier must have a name.";

/// Start of the first `class {}` that is a statement. TypeScript's parser and the one of Oxc accept it, and
/// the parsers of ESLint do not.
fn nameless_class(program: &Program, text: &str) -> Option<usize> {
    // Nearly every file has none, and then this is a search for one word
    let may_have_one = text.match_indices("class").any(|(at, word)| {
        let next = text[at + word.len()..].trim_start();
        next.starts_with('{') || next.starts_with("extends") || next.starts_with("implements")
    });
    if !may_have_one {
        return None;
    }
    let mut finder = NamelessClass::default();
    finder.visit_program(program);
    finder.0.map(|start| start as usize)
}

/// Finds what [`nameless_class`] looks for.
#[derive(Default)]
struct NamelessClass(Option<u32>);

impl<'a> Visit<'a> for NamelessClass {
    fn visit_export_default_declaration(&mut self, export: &ExportDefaultDeclaration<'a>) {
        match &export.declaration {
            // Only this one needs no name
            ExportDefaultDeclarationKind::ClassDeclaration(class) => {
                self.visit_class_body(&class.body);
            }
            _ => walk::walk_export_default_declaration(self, export),
        }
    }

    fn visit_export_declaration(&mut self, export: &ExportDeclaration<'a>) {
        if matches!(&export.declaration, Declaration::ClassDeclaration(class) if class.id.is_none())
        {
            self.0.get_or_insert(export.span.start);
        }
        walk::walk_export_declaration(self, export);
    }

    fn visit_class(&mut self, class: &Class<'a>) {
        if class.is_declaration() && class.id.is_none() {
            self.0.get_or_insert(class.span.start);
        }
        walk::walk_class(self, class);
    }
}

/// Message and place of a mistake that TypeScript's parser accepts, and typescript-eslint does not.
fn typescript_eslint_error(message: &str, text: &str, offset: usize) -> (String, usize) {
    if message == "Invalid class declaration" {
        return (NAMELESS_CLASS.to_string(), offset);
    }
    // `export const` at the end of the file
    let before = text[..offset].trim_end();
    if let Some(before) = ["const", "let", "var"].iter().find_map(|word| before.strip_suffix(word))
    {
        let start = before.trim_end().strip_suffix("export").unwrap_or(before).len();
        let message = "A variable declaration list must have at least one variable declarator.";
        return (message.to_string(), start);
    }
    (message.to_string(), offset)
}

fn is_word(char: char) -> bool {
    char.is_alphanumeric() || matches!(char, '$' | '_')
}

/// Finds `return` outside of a function in front of another mistake.
///
/// ESLint's parser refuses it as soon as it reads it, and Oxc after the whole statement.
fn early_return(text: &str) -> Option<usize> {
    let mut places = text.match_indices("return").map(|(at, _)| at);
    places.find(|&at| {
        let is_whole = !text[..at].ends_with(is_word) && !text[at + 6..].starts_with(is_word);
        // Everything in front of it is a program of its own, so it starts a statement there
        is_whole && {
            let allocator = Allocator::default();
            let source_type = SourceType::mjs().with_jsx(true);
            Source::from_str(&text[..at], source_type, &allocator).parse().diagnostics.is_empty()
        }
    })
}

/// The word, text or sign at the start of a text.
fn token_at(text: &str) -> &str {
    let Some(first) = text.chars().next() else { return "" };
    let length = if is_word(first) || first == '#' {
        // The name of a private member starts with `#`
        let start = usize::from(first == '#');
        text[start..].find(|char| !is_word(char)).map_or(text.len(), |at| start + at)
    } else if matches!(first, '\'' | '"') {
        text[1..].find(first).map_or(text.len(), |at| at + 2)
    } else {
        let sign = SIGNS.iter().find(|sign| text.starts_with(**sign));
        sign.map_or(first.len_utf8(), |sign| sign.len())
    };
    &text[..length]
}

/// Signs of more than one character, the longest first.
const SIGNS: [&str; 33] = [
    ">>>=", "...", "===", "!==", "**=", "<<=", ">>=", ">>>", "&&=", "||=", "??=", "=>", "==", "!=",
    "<=", ">=", "&&", "||", "??", "?.", "++", "--", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=",
    "<<", ">>", "**",
];

/// A module that a file names. It gets resolved when a rule first asks for it.
#[derive(Debug, Default)]
pub struct Target {
    pub specifier: String,
    /// The answer for the file that names it. All linted files share it.
    resolved: OnceLock<Resolved>,
}

impl Target {
    pub fn new(specifier: &str) -> Self {
        Self { specifier: specifier.to_string(), resolved: OnceLock::new() }
    }

    /// Path of the module, or `None` for one that is missing or a part of Node.js.
    ///
    /// @param `from` - The file that names it.
    pub fn path(&self, from: &str, imports: &ImportContext) -> Option<Arc<str>> {
        let resolved = self.resolved.get_or_init(|| {
            imports.settings.resolve(&self.specifier, from).unwrap_or(Resolved::NotFound)
        });
        match resolved {
            Resolved::Path(path) => Some(Arc::clone(path)),
            Resolved::Core => None,
            Resolved::NotFound => imports.find_from_linted_file(&self.specifier),
        }
    }
}

/// What one import or re-export takes from another file.
#[derive(Debug)]
pub struct Edge {
    pub target: Target,
    /// Place and line of the specifier.
    pub start: u32,
    pub line: usize,
    pub is_type_only: bool,
    pub is_dynamic: bool,
    pub names: Vec<String>,
    pub has_default: bool,
    pub has_namespace: bool,
}

type Entry<T> = (Option<SystemTime>, Option<Arc<T>>);

/// Modules by path, and by the parser that reads them.
///
/// `ImportSettings` holds one. An entry counts until the file changes.
#[derive(Debug)]
pub struct ModuleCache<T>(HashMap<(String, Reader), Entry<T>, FxBuildHasher>);

impl<T> Default for ModuleCache<T> {
    fn default() -> Self {
        Self(HashMap::default())
    }
}

impl<T> ModuleCache<T> {
    /// Gives a module from the cache or reads it.
    ///
    /// @param `read` - Gets the text. It gives `None` for a file that is no module.
    pub fn get_or_read(
        &self,
        path: &str,
        reader: Reader,
        read: impl FnOnce(&str) -> Option<T>,
    ) -> Option<Arc<T>> {
        let modified = fs::metadata(path).ok()?.modified().ok();
        let key = (path.to_string(), reader);
        let cache = self.0.pin();
        if let Some((known, module)) = cache.get(&key)
            && *known == modified
        {
            return module.clone();
        }
        let module = read(&read_text(path)?).map(Arc::new);
        cache.insert(key, (modified, module.clone()));
        module
    }
}

impl ImportSettings {
    /// The parser that ESLint runs for a file.
    ///
    /// The setting `parsers` decides by the extension. The parser of the linted file comes next.
    pub fn reader_of(&self, path: &str, is_linted_as_typescript: bool) -> Reader {
        match self.alternate_parser(path).or(self.parser.as_deref()) {
            Some(parser) if parser.contains("typescript") => Reader::TypeScript,
            Some(parser) if parser.contains("babel") => Reader::Babel,
            None if is_linted_as_typescript => Reader::TypeScript,
            _ => Reader::Espree,
        }
    }

    /// The parser that the setting `parsers` names for a file.
    pub fn alternate_parser(&self, path: &str) -> Option<&str> {
        let extension = node_path::extname(path);
        self.parsers
            .iter()
            .find(|(_, extensions)| extensions.iter().any(|other| other == extension))
            .map(|(parser, _)| parser.as_str())
    }
}

/// Reads a file without its byte order mark.
pub fn read_text(path: &str) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    Some(text.strip_prefix('\u{feff}').unwrap_or(&text).to_string())
}

/// A parsed file.
pub struct ParsedModule<'p, 'a> {
    pub program: &'p Program<'a>,
    pub text: &'p str,
    original: Original,
    docstyle: &'p [String],
    /// Whether any comment can hold what `no-deprecated` looks for.
    has_deprecation: bool,
    /// Whether only the lexer can read the file. What the originals ask a parser for is missing then.
    pub is_broken: bool,
    /// Whether Babel reads the file, so that its types are the ones of Flow.
    pub is_babel: bool,
}

/// How an original reads a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Reader {
    /// The lexer of `eslint-plugin-import-x`, which accepts most mistakes.
    Lexer,
    /// ESLint's own parser
    Espree,
    TypeScript,
    /// `@babel/eslint-parser`, with Flow types and `export a from "b"`
    Babel,
}

/// Parses a file and passes its tree on.
///
/// # Errors
/// Returns the first error of the parser.
pub fn parse<R>(
    path: &str,
    text: &str,
    reader: Reader,
    imports: &ImportContext,
    read: impl FnOnce(&ParsedModule) -> R,
) -> Result<R, ParseError> {
    let is_typescript = reader == Reader::TypeScript;
    let source_type = if is_typescript {
        SourceType::from_path(path)
            .ok()
            .filter(|source_type| source_type.is_typescript())
            // The TypeScript parser reads other files as JavaScript with types
            .unwrap_or_else(|| SourceType::mjs().with_typescript(true).with_jsx(true))
            .with_module(true)
    } else {
        SourceType::mjs().with_jsx(true)
    };
    let allocator = Allocator::default();
    let mut parsed = Source::from_str(text, source_type, &allocator).parse();
    let without_pragma;
    if text.contains("@flow") && !parsed.diagnostics.is_empty() {
        // Oxc refuses a file with this comment as a whole. The parsers of ESLint do not look at it.
        without_pragma = text.cow_replace("@flow", "@f_ow");
        parsed = Source::from_str(&without_pragma, source_type, &allocator).parse();
    }
    if matches!(reader, Reader::TypeScript | Reader::Babel) {
        parsed.diagnostics.retain(|error| !is_outer_return(error));
    }
    let rewritten;
    if reader == Reader::Babel && !parsed.diagnostics.is_empty() {
        rewritten = import_babel::rewrite(text);
        // Without types first, because `<T>a` is JSX in JavaScript
        for source_type in [source_type, source_type.with_typescript(true)] {
            let mut attempt = Source::from_str(&rewritten, source_type, &allocator).parse();
            attempt.diagnostics.retain(|error| !is_outer_return(error) && !is_type_of_flow(error));
            if attempt.diagnostics.is_empty() {
                parsed = attempt;
                break;
            }
        }
    }
    if is_typescript
        && !parsed.fatal_error
        && is_accepted_by_typescript_eslint(&parsed.diagnostics, &parsed.program)
    {
        // typescript-eslint leaves these to `tsc`, such as `export const a;`
        parsed.diagnostics.clear();
    }
    let is_refused = match reader {
        Reader::Lexer => parsed.fatal_error,
        Reader::Espree | Reader::TypeScript | Reader::Babel => !parsed.diagnostics.is_empty(),
    };
    if is_refused {
        return Err(ParseError::new(&parsed.diagnostics, path, text, is_typescript));
    }
    if reader != Reader::Lexer
        && let Some(start) = nameless_class(&parsed.program, text)
    {
        // The other parsers stop at what stands in place of the name
        let (message, offset) = if is_typescript {
            (NAMELESS_CLASS.to_string(), start)
        } else {
            let class = text[start..].find("class").map_or(0, |at| at + "class".len());
            espree_error("Unexpected token", text, skip_spaces(text, start + class), text.len())
        };
        return Err(ParseError::at(message, text, offset, is_typescript));
    }
    let docstyle = imports.settings.docstyle.as_slice();
    Ok(read(&ParsedModule {
        program: &parsed.program,
        text,
        original: imports.original,
        docstyle,
        has_deprecation: parsed.diagnostics.is_empty() && has_deprecation(text, docstyle),
        is_broken: !parsed.diagnostics.is_empty(),
        is_babel: reader == Reader::Babel,
    }))
}

/// Whether a text can hold a deprecation.
pub fn has_deprecation(text: &str, docstyle: &[String]) -> bool {
    text.contains("@deprecated")
        || (docstyle.iter().any(|style| style == "tomdoc") && text.contains("Deprecated:"))
}

impl<'p> ParsedModule<'p, '_> {
    /// The tree of the statements that `broken_module.rs` keeps, with the text of the file.
    pub fn of_broken(&self, text: &'p str) -> Self {
        Self { text, is_broken: true, ..*self }
    }

    /// Text of a comment without its delimiters.
    fn text_of(&self, comment: &Comment) -> &str {
        comment.content_span().source_text(self.text)
    }

    /// Comments right in front of a node, with nothing but spaces in between.
    fn comments_before(&self, start: u32) -> &[Comment] {
        let comments = &self.program.comments;
        let end = comments.partition_point(|comment| comment.span.end <= start);
        let mut first = end;
        let mut below = start;
        while first > 0 {
            let comment = &comments[first - 1];
            let gap = Span::new(comment.span.end, below).source_text(self.text);
            if !gap.trim().is_empty() {
                break;
            }
            below = comment.span.start;
            first -= 1;
        }
        &comments[first..end]
    }

    /// Text of `@deprecated` in the comments of the first node that has any.
    pub fn deprecation_of(&self, starts: &[u32]) -> Option<String> {
        if !self.has_deprecation {
            return None;
        }
        let comments =
            starts.iter().map(|start| self.comments_before(*start)).find(|it| !it.is_empty())?;
        let mut tags: Option<Vec<DocTag>> = None;
        for style in self.docstyle {
            let found = match style.as_str() {
                "jsdoc" => comments
                    .iter()
                    .rfind(|comment| comment.is_block())
                    .map(|comment| tags_of(self.text_of(comment), self.original)),
                "tomdoc" => tomdoc_tag(comments.iter().map(|comment| self.text_of(comment)))
                    .map(|tag| vec![tag]),
                _ => None,
            };
            // The last style wins in one original, and the first one in the other
            if found.is_some() && (tags.is_none() || self.original == Original::Import) {
                tags = found;
            }
        }
        deprecation_in(tags?)
    }

    /// Text of `@deprecated` in the comment with `@module`, which is about the whole file.
    pub fn module_deprecation(&self) -> Option<String> {
        if !self.has_deprecation {
            return None;
        }
        let comments = self.program.comments.iter().filter(|comment| comment.is_block());
        let mut tags = comments.map(|comment| tags_of(self.text_of(comment), self.original));
        deprecation_in(tags.find(|tags| tags.iter().any(|tag| tag.title == "module"))?)
    }

    /// Names from `@typedef` and `@callback`.
    pub fn jsdoc_types(&self) -> FxHashSet<String> {
        if !self.text.contains("@typedef") && !self.text.contains("@callback") {
            return FxHashSet::default();
        }
        let comments = self.program.comments.iter().filter(|comment| comment.is_block());
        let texts = comments.map(|comment| self.text_of(comment));
        texts
            .filter(|text| text.starts_with('*'))
            .flat_map(|text| tags_of(text, self.original))
            .filter(|tag| matches!(tag.title.as_str(), "typedef" | "callback"))
            .map(|tag| tag.name)
            .collect()
    }

    /// Whether the specifier is the `a` of `export a from "b"`.
    pub fn is_default_from(
        &self,
        export: &ExportFromDeclaration,
        specifier: &ExportSpecifier,
    ) -> bool {
        self.is_babel
            && import_babel::is_default_from(self.text, export.span.start, specifier.span.start)
    }

    /// Whether the `export` at a place is an `opaque type` of Flow. The originals miss its name.
    pub fn is_opaque_type(&self, export_start: u32) -> bool {
        self.is_babel && import_babel::is_opaque(self.text, export_start)
    }

    pub fn line_of(&self, offset: u32) -> usize {
        self.text[..offset as usize].matches('\n').count() + 1
    }

    /// Calls a function for each `import()` in the file, in source order.
    pub fn for_each_dynamic_import(&self, call: impl FnMut(&ImportExpression)) {
        if self.text.contains("import") {
            for_each_import_call(self.program, call);
        }
    }
}

pub fn for_each_import_call(program: &Program, call: impl FnMut(&ImportExpression)) {
    let mut finder = DynamicImports { call };
    finder.visit_program(program);
}

fn deprecation_in(tags: Vec<DocTag>) -> Option<String> {
    tags.into_iter().find(|tag| tag.title == "deprecated").map(|tag| tag.description)
}

struct DynamicImports<F> {
    call: F,
}

impl<'a, F: FnMut(&ImportExpression)> Visit<'a> for DynamicImports<F> {
    fn visit_import_expression(&mut self, import: &ImportExpression<'a>) {
        (self.call)(import);
        walk_import_expression(self, import);
    }
}

/// Whether the text can hold an `import` or `export` statement, without a parser.
///
/// Each original has a regular expression for it, and skips a file that does not match.
pub fn is_maybe_module(text: &str, original: Original) -> bool {
    if text.contains("import(") {
        return true;
    }
    ["export", "import"].into_iter().any(|word| {
        text.match_indices(word).any(|(at, _)| {
            let is_import_x = original == Original::ImportX;
            let before = text[..at].trim_end_matches(super::import::is_space);
            let is_line_start = before.is_empty()
                || text[before.len()..at].contains(['\n', '\r', '\u{2028}', '\u{2029}']);
            let starts = is_line_start
                || before.ends_with([';', '}', ')'])
                || (is_import_x && before.ends_with("*/"));
            let after = &text[at + word.len()..];
            let is_word = |char: char| char.is_ascii_alphanumeric() || char == '_';
            let ends = if is_import_x {
                !after.starts_with(is_word)
            } else {
                let rest = after.trim_start_matches(super::import::is_space);
                rest.starts_with(['{', '*', '='])
                    || (rest.len() < after.len() && rest.starts_with(is_word))
            };
            starts && ends
        })
    })
}

/// Text of an exported name, also of one in quotes.
pub fn name_of(name: &ModuleExportName) -> String {
    match name {
        ModuleExportName::IdentifierName(name) => name.name.to_string(),
        ModuleExportName::IdentifierReference(name) => name.name.to_string(),
        ModuleExportName::StringLiteral(name) => js_text(name.value).into_owned(),
    }
}

/// Calls a function for the names in a pattern, the way `recursivePatternCapture` finds them.
///
/// It takes the left side of a default value without a look inside, and so misses names there.
pub fn for_each_name<'a>(
    pattern: &BindingPattern<'a>,
    call: &mut impl FnMut(&BindingIdentifier<'a>),
) {
    match pattern {
        BindingPattern::BindingIdentifier(name) => call(name),
        BindingPattern::ObjectPattern(object) => {
            for property in &object.properties {
                for_each_name(&property.value, call);
            }
            if let Some(rest) = &object.rest {
                for_each_direct_name(&rest.argument, call);
            }
        }
        BindingPattern::ArrayPattern(array) => {
            for element in array.elements.iter().filter_map(|element| element.as_binding_pattern())
            {
                for_each_name(element, call);
            }
            if let Some(rest) = &array.rest {
                for_each_direct_name(&rest.argument, call);
            }
        }
        BindingPattern::AssignmentPattern(assignment) => {
            for_each_direct_name(&assignment.left, call);
        }
    }
}

fn for_each_direct_name<'a>(
    pattern: &BindingPattern<'a>,
    call: &mut impl FnMut(&BindingIdentifier<'a>),
) {
    if let BindingPattern::BindingIdentifier(name) = pattern {
        call(name);
    }
}

/// Groups edges by the file that they lead to, in the order of the first one.
pub fn group_by_path<'e>(
    edges: &'e [Edge],
    from: &str,
    imports: &ImportContext,
) -> Vec<(Arc<str>, Vec<&'e Edge>)> {
    let mut groups: IndexMap<Arc<str>, Vec<&Edge>, FxBuildHasher> = IndexMap::default();
    for edge in edges {
        let Some(path) = edge.target.path(from, imports) else { continue };
        let group = groups.entry(path).or_default();
        // One original only keeps the last `import()` of a file
        if edge.is_dynamic && imports.original == Original::Import {
            group.clear();
        }
        group.push(edge);
    }
    groups.into_iter().collect()
}
