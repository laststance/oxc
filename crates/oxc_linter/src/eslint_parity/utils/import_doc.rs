//! Tags of doc comments, as the import plugins read them.
//!
//! `eslint-plugin-import` uses the npm package `doctrine`, `eslint-plugin-import-x` uses
//! `comment-parser`. Only `no-deprecated` and `namespace` need them. The React rules read `@extends`
//! with `doctrine` too.

use cow_utils::CowUtils;

use oxc_syntax::identifier::{is_identifier_part, is_identifier_start};

use super::import::{Original, is_space, trim};

/// A tag such as `@deprecated use b`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocTag {
    pub title: String,
    pub name: String,
    pub description: String,
}

/// Reads the tags of a block comment.
///
/// @param `text` - What is between `/*` and `*/`.
pub fn tags_of(text: &str, original: Original) -> Vec<DocTag> {
    match original {
        Original::Import => doctrine_tags(text),
        Original::ImportX => comment_parser_tags(text),
    }
}

/// `doctrine.parse(text, { unwrap: true }).tags`. Only tags such as `@extends` have a name here.
///
/// @param `text` - What is between `/*` and `*/`.
pub fn doctrine_tags(text: &str) -> Vec<DocTag> {
    Doctrine::new(text).tags()
}

/// Reads `Deprecated: use b` in the TomDoc style, which looks at all comments as one text.
pub fn tomdoc_tag<'t>(comments: impl Iterator<Item = &'t str>) -> Option<DocTag> {
    let lines: Vec<&str> = comments.map(trim).take_while(|line| !line.is_empty()).collect();
    let text = lines.join(" ");
    let title = ["Public", "Internal", "Deprecated"]
        .into_iter()
        .find(|title| text.strip_prefix(title).is_some_and(|rest| rest.starts_with(':')))?;
    let description = text[title.len() + 1..].trim_start_matches(is_space);
    let description = description.split(is_line_end).next().unwrap_or_default();
    (!description.is_empty()).then(|| DocTag {
        title: title.cow_to_ascii_lowercase().into_owned(),
        name: String::new(),
        description: description.to_string(),
    })
}

fn is_line_end(char: char) -> bool {
    matches!(char, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// A space that is no line break.
fn is_blank(char: char) -> bool {
    is_space(char) && !is_line_end(char)
}

/// The parser of `doctrine` 2 with `unwrap`.
struct Doctrine {
    source: Vec<char>,
    index: usize,
    /// Whether the package threw, which leaves no tag at all.
    has_thrown: bool,
}

impl Doctrine {
    fn new(text: &str) -> Self {
        Self { source: unwrap_comment(text).chars().collect(), index: 0, has_thrown: false }
    }

    fn char(&self) -> Option<char> {
        self.source.get(self.index).copied()
    }

    fn text(&self, start: usize, end: usize) -> String {
        let text: String = self.source[start.min(end)..end].iter().collect();
        trim(&text).to_string()
    }

    fn tags(mut self) -> Vec<DocTag> {
        // The description ends at the first `@` that starts a line
        let mut is_allowed = true;
        while let Some(char) = self.char().filter(|char| !is_allowed || *char != '@') {
            is_allowed = is_line_end(char) || (is_allowed && is_blank(char));
            self.index += 1;
        }
        let mut tags = vec![];
        // A tag with a mistake ends the list
        while let Some(tag) = self.tag() {
            tags.push(tag);
        }
        if self.has_thrown { vec![] } else { tags }
    }

    fn tag(&mut self) -> Option<DocTag> {
        while self.char()? != '@' {
            self.index += 1;
        }
        self.index += 1;
        let start = self.index;
        while self.char().is_some_and(|char| char.is_ascii_alphanumeric()) {
            self.index += 1;
        }
        let title: String = self.source[start..self.index].iter().collect();
        if title.is_empty() {
            return None;
        }
        let end = self.end_of_tag();
        let mut tag =
            DocTag { title: title.clone(), name: String::new(), description: String::new() };
        let is_read = match title.cow_to_ascii_lowercase().as_ref() {
            "deprecated" | "since" | "summary" | "todo" | "version" => {
                tag.description = self.description(end);
                true
            }
            "private" | "protected" | "public" => {
                self.skip_type(end);
                tag.description = self.description(end);
                true
            }
            "access" => {
                matches!(self.text(self.index, end).as_str(), "private" | "protected" | "public")
            }
            "kind" => KINDS.contains(&self.text(self.index, end).as_str()),
            "variation" => {
                let text = self.text(self.index, end);
                let digits = text.trim_start_matches(['-', '+', '.']);
                digits.starts_with(|char: char| char.is_ascii_digit())
                    || digits.starts_with("Infinity")
            }
            "global" | "inner" | "instance" | "readonly" | "static" => self.is_at_end(end),
            "alias" | "mixes" | "name" | "requires" => {
                self.name_path(end).is_some() && self.is_at_end(end)
            }
            "mixin" | "method" | "func" | "function" => {
                self.name_path(end);
                self.is_at_end(end)
            }
            "augments" | "constructor" | "class" | "extends" | "member" | "module" | "var"
            | "namespace" => {
                self.skip_type(end);
                tag.name = self.name_path(end).unwrap_or_default();
                self.is_at_end(end)
            }
            "typedef" => {
                let has_type = self.skip_type(end);
                if has_type {
                    self.name_path(end);
                }
                has_type
            }
            "this" => {
                if self.text(self.index, end).starts_with('{') {
                    let text = self.type_text(end);
                    let form = text.and_then(|text| TypeParser::read(&text, false));
                    self.has_thrown |= form.is_none();
                    matches!(form, Some(TypeForm::Name | TypeForm::Union)) && self.is_at_end(end)
                } else {
                    self.name_path(end).is_some() && self.is_at_end(end)
                }
            }
            "param" | "argument" | "arg" => self.param(end),
            // These two take `{a=}` and `{...a}`, like a parameter
            "property" | "prop" => {
                let text = self.type_text(end);
                text.is_some_and(|text| TypeParser::read(&text, true).is_some())
                    && self.name_path(end).is_some()
            }
            // A type is required, except for `@returns`
            "define" | "enum" | "implements" | "type" => self.skip_type(end),
            "return" | "returns" => !self.starts_with_type(end) || self.skip_type(end),
            _ => true,
        };
        self.index = self.index.max(end);
        is_read.then_some(tag)
    }

    /// Where the next line that starts with `@` begins, or the end.
    fn end_of_tag(&self) -> usize {
        let mut is_waiting = false;
        for (index, char) in self.source.iter().enumerate().skip(self.index) {
            if is_line_end(*char) {
                is_waiting = true;
            } else if is_waiting {
                if *char == '@' {
                    return index;
                }
                is_waiting = is_blank(*char);
            }
        }
        self.source.len()
    }

    fn description(&self, end: usize) -> String {
        let text = self.text(self.index, end);
        match text.strip_prefix('-') {
            Some(rest) if rest.starts_with(is_space) => rest.chars().skip(1).collect(),
            _ => text,
        }
    }

    fn is_at_end(&self, end: usize) -> bool {
        self.text(self.index, end).is_empty()
    }

    fn starts_with_type(&self, end: usize) -> bool {
        let rest = self.source[self.index.min(end)..end].iter();
        rest.copied().find(|char| !is_blank(*char)) == Some('{')
    }

    /// Skips `{type}`.
    ///
    /// @returns Whether there is a type that `doctrine` can read. It knows no `import("a").b`.
    fn skip_type(&mut self, end: usize) -> bool {
        self.type_text(end).is_some_and(|text| TypeParser::read(&text, false).is_some())
    }

    /// Skips braces and gives what is in them, without line breaks.
    fn type_text(&mut self, end: usize) -> Option<Vec<char>> {
        while self.char().is_some_and(is_blank) {
            self.index += 1;
        }
        if self.char() != Some('{') {
            return None;
        }
        let mut text = vec![];
        let mut depth = 0;
        while self.index < end {
            let char = self.source[self.index];
            self.index += 1;
            match char {
                '{' => depth += 1,
                '}' => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                return Some(text.split_off(1));
            }
            if !is_line_end(char) {
                text.push(char);
            }
        }
        None
    }

    /// Reads the type and the name of `@param`.
    fn param(&mut self, end: usize) -> bool {
        let has_braces = self.starts_with_type(end);
        let text = self.type_text(end);
        let is_valid = text.as_ref().is_some_and(|text| TypeParser::read(text, true).is_some());
        if has_braces && !is_valid {
            return false;
        }
        let mut has_type = has_braces;
        if self.name_path(end).is_none() {
            // A type that is only a name takes the place of the name
            has_type = false;
            let form = text.and_then(|text| TypeParser::read(&text, true));
            if form != Some(TypeForm::Name) {
                return false;
            }
        }
        has_type || !self.text(self.index, end).starts_with('[')
    }

    /// Reads a name such as `module:a/b.c`.
    fn name_path(&mut self, end: usize) -> Option<String> {
        while self.char().is_some_and(is_space) {
            self.index += 1;
        }
        if self.index == end || self.char() == Some('[') {
            return None;
        }
        let start = self.index;
        self.identifier();
        let word: String = self.source[start..self.index].iter().collect();
        if self.char() == Some(':') && matches!(word.as_str(), "module" | "external" | "event") {
            self.index += 1;
            self.identifier();
        }
        if self.source[self.index..].starts_with(&['[', ']']) {
            self.index += 2;
        }
        while matches!(self.char(), Some('.' | '/' | '#' | '-' | '~')) {
            self.index += 1;
            self.identifier();
        }
        // Without an identifier, `doctrine` takes the text `null` for the name
        Some(self.text(start, self.index))
    }

    /// Skips an identifier, if there is one. A tag ends at an `@`, which it cannot hold.
    fn identifier(&mut self) {
        // `doctrine` looks at the next character without asking whether the comment has one
        self.has_thrown |= self.index == self.source.len();
        if self.char().is_some_and(|char| char.is_ascii_digit() || starts_identifier(char)) {
            while self.char().is_some_and(|char| is_identifier_part(char) && is_one_unit(char)) {
                self.index += 1;
            }
        }
    }
}

/// What a type is. In `function(a: b)`, a colon can only follow a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TypeForm {
    Name,
    /// `a|b` or `(a)`
    Union,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TypeToken {
    Name(String),
    Text,
    Number,
    /// `...`
    Rest,
    /// `.<`
    DotLess,
    Sign(char),
    End,
}

/// Checks the type syntax of `doctrine`. Each function gives `None` for a mistake.
struct TypeParser<'t> {
    source: &'t [char],
    index: usize,
    token: TypeToken,
}

impl<'t> TypeParser<'t> {
    /// Reads a whole type, or gives `None` for one that the package refuses.
    fn read(source: &'t [char], is_param: bool) -> Option<TypeForm> {
        let mut parser = Self { source, index: 0, token: TypeToken::End };
        parser.next()?;
        let mut form = TypeForm::Other;
        if is_param && parser.token == TypeToken::Rest {
            parser.next()?;
            parser.top()?;
        } else {
            form = parser.top()?;
            if is_param && parser.is_sign('=') {
                parser.next()?;
                form = TypeForm::Other;
            }
        }
        (parser.token == TypeToken::End).then_some(form)
    }

    fn is_sign(&self, sign: char) -> bool {
        self.token == TypeToken::Sign(sign)
    }

    fn expect(&mut self, sign: char) -> Option<()> {
        if self.is_sign(sign) { self.next() } else { None }
    }

    fn peek(&self, ahead: usize) -> Option<char> {
        self.source.get(self.index + ahead).copied()
    }

    fn next(&mut self) -> Option<()> {
        while self.peek(0).is_some_and(is_blank) {
            self.index += 1;
        }
        let Some(char) = self.peek(0) else {
            self.token = TypeToken::End;
            return Some(());
        };
        self.token = match char {
            '\'' | '"' => {
                self.index += 1;
                while self.peek(0)? != char {
                    self.index += if self.peek(0) == Some('\\') { 2 } else { 1 };
                }
                self.index += 1;
                TypeToken::Text
            }
            '.' if self.peek(1) == Some('<') => {
                self.index += 2;
                TypeToken::DotLess
            }
            '.' if self.peek(1) == Some('.') && self.peek(2) == Some('.') => {
                self.index += 3;
                TypeToken::Rest
            }
            '.' if !self.peek(1).is_some_and(|char| char.is_ascii_digit()) => return None,
            '.' | '-' | '0'..='9' => self.number()?,
            ':' | ',' | '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | '*' | '|' | '?' | '!'
            | '=' => {
                self.index += 1;
                TypeToken::Sign(char)
            }
            _ => {
                let start = self.index;
                self.index += 1;
                while let Some(char) = self.peek(0)
                    && !"><(){}[],:*|?!=".contains(char)
                    && !is_space(char)
                {
                    if char == '.' {
                        match self.peek(1) {
                            // A dot at the end makes the token illegal
                            None => return None,
                            Some('<') => break,
                            _ => {}
                        }
                    }
                    self.index += 1;
                }
                TypeToken::Name(self.source[start..self.index].iter().collect())
            }
        };
        Some(())
    }

    fn number(&mut self) -> Option<TypeToken> {
        let digits = |parser: &mut Self| {
            let start = parser.index;
            while parser.peek(0).is_some_and(|char| char.is_ascii_digit()) {
                parser.index += 1;
            }
            parser.index > start
        };
        let starts_with_zero = self.peek(0) == Some('0');
        if self.peek(0) != Some('.') {
            self.index += 1;
            if starts_with_zero && matches!(self.peek(0), Some('x' | 'X')) {
                self.index += 1;
                let start = self.index;
                while self.peek(0).is_some_and(|char| char.is_ascii_hexdigit()) {
                    self.index += 1;
                }
                let is_end = !self.peek(0).is_some_and(starts_identifier);
                return (self.index > start && is_end).then_some(TypeToken::Number);
            }
            if starts_with_zero && matches!(self.peek(0), Some('0'..='9')) {
                while matches!(self.peek(0), Some('0'..='7')) {
                    self.index += 1;
                }
                let is_end = !self
                    .peek(0)
                    .is_some_and(|char| starts_identifier(char) || char.is_ascii_digit());
                return is_end.then_some(TypeToken::Number);
            }
            digits(self);
        }
        if self.peek(0) == Some('.') {
            self.index += 1;
            digits(self);
        }
        if matches!(self.peek(0), Some('e' | 'E')) {
            self.index += 1;
            if matches!(self.peek(0), Some('+' | '-')) {
                self.index += 1;
            }
            if !digits(self) {
                return None;
            }
        }
        (!self.peek(0).is_some_and(starts_identifier)).then_some(TypeToken::Number)
    }

    /// A type, or several with `|` between them.
    fn top(&mut self) -> Option<TypeForm> {
        let mut form = self.expression()?;
        while self.is_sign('|') {
            self.next()?;
            self.expression()?;
            form = TypeForm::Union;
        }
        Some(form)
    }

    fn expression(&mut self) -> Option<TypeForm> {
        if self.is_sign('?') {
            self.next()?;
            let is_alone = self.token == TypeToken::End
                || matches!(self.token, TypeToken::Sign(',' | '=' | '}' | ')' | '|' | ']' | '>'));
            if !is_alone {
                self.basic()?;
            }
            return Some(TypeForm::Other);
        }
        if self.is_sign('!') {
            self.next()?;
            self.basic()?;
            return Some(TypeForm::Other);
        }
        let name = self.basic()?;
        if self.is_sign('!') || self.is_sign('?') {
            self.next()?;
            return Some(TypeForm::Other);
        }
        if self.is_sign('[') {
            self.next()?;
            self.expect(']')?;
            return Some(TypeForm::Other);
        }
        Some(name)
    }

    fn basic(&mut self) -> Option<TypeForm> {
        match self.token.clone() {
            TypeToken::Sign('*') | TypeToken::Text | TypeToken::Number => self.next()?,
            TypeToken::Sign('(') => {
                self.next()?;
                if !self.is_sign(')') {
                    self.expression()?;
                    while !self.is_sign(')') {
                        self.expect('|')?;
                        self.expression()?;
                    }
                }
                self.next()?;
                return Some(TypeForm::Union);
            }
            TypeToken::Sign('[') => {
                self.next()?;
                while !self.is_sign(']') {
                    let is_rest = self.token == TypeToken::Rest;
                    if is_rest {
                        self.next()?;
                    }
                    self.expression()?;
                    if is_rest {
                        break;
                    }
                    if !self.is_sign(']') {
                        self.expect(',')?;
                    }
                }
                self.expect(']')?;
            }
            TypeToken::Sign('{') => {
                self.next()?;
                if self.is_sign(',') {
                    self.next()?;
                } else {
                    while !self.is_sign('}') {
                        if !matches!(
                            self.token,
                            TypeToken::Name(_) | TypeToken::Text | TypeToken::Number
                        ) {
                            return None;
                        }
                        self.next()?;
                        if self.is_sign(':') {
                            self.next()?;
                            self.expression()?;
                        }
                        if !self.is_sign('}') {
                            self.expect(',')?;
                        }
                    }
                }
                self.expect('}')?;
            }
            TypeToken::Name(name) => {
                if matches!(name.as_str(), "null" | "undefined" | "true" | "false") {
                    self.next()?;
                    return Some(TypeForm::Other);
                }
                if name == "function" {
                    let start = self.index;
                    if self.function().is_some() {
                        return Some(TypeForm::Other);
                    }
                    (self.index, self.token) = (start, TypeToken::Name(name));
                }
                return self.type_name();
            }
            _ => return None,
        }
        Some(TypeForm::Other)
    }

    fn type_name(&mut self) -> Option<TypeForm> {
        let TypeToken::Name(name) = self.token.clone() else { return None };
        self.next()?;
        if self.is_sign(':') && matches!(name.as_str(), "module" | "external" | "event") {
            self.next()?;
            if !matches!(self.token, TypeToken::Name(_)) {
                return None;
            }
            self.next()?;
        }
        if !self.is_sign('<') && self.token != TypeToken::DotLess {
            return Some(TypeForm::Name);
        }
        self.next()?;
        self.top()?;
        while self.is_sign(',') {
            self.next()?;
            self.top()?;
        }
        self.expect('>')?;
        Some(TypeForm::Other)
    }

    /// `function(new: a, b, c=): d`
    fn function(&mut self) -> Option<()> {
        self.next()?;
        self.expect('(')?;
        let is_bound =
            matches!(&self.token, TypeToken::Name(name) if name == "this" || name == "new");
        if is_bound {
            self.next()?;
            self.expect(':')?;
            self.type_name()?;
            if self.is_sign(',') {
                self.next()?;
                self.parameters()?;
            }
        } else {
            self.parameters()?;
        }
        self.expect(')')?;
        if self.is_sign(':') {
            self.next()?;
            self.expression()?;
        }
        Some(())
    }

    fn parameters(&mut self) -> Option<()> {
        let mut has_optional = false;
        while !self.is_sign(')') {
            if self.token == TypeToken::Rest {
                self.next()?;
            }
            let name = self.expression()?;
            if name == TypeForm::Name && self.is_sign(':') {
                self.next()?;
                self.expression()?;
            }
            if self.is_sign('=') {
                self.next()?;
                has_optional = true;
            } else if has_optional {
                return None;
            }
            if !self.is_sign(')') {
                self.expect(',')?;
            }
        }
        Some(())
    }
}

fn starts_identifier(char: char) -> bool {
    is_identifier_start(char) && is_one_unit(char)
}

/// Whether a character is one unit of UTF-16. `doctrine` looks at single units.
fn is_one_unit(char: char) -> bool {
    char.len_utf16() == 1
}

const KINDS: [&str; 11] = [
    "class",
    "constant",
    "event",
    "external",
    "file",
    "function",
    "member",
    "mixin",
    "module",
    "namespace",
    "typedef",
];

/// Removes the `*` at the start of each line.
fn unwrap_comment(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    while !rest.is_empty() {
        let end = rest.find(is_line_end).unwrap_or(rest.len());
        let (line, after) = rest.split_at(end);
        let content = line.trim_start_matches(is_blank);
        let content = match content.strip_prefix('*') {
            // One space after the star belongs to it
            Some(content) => content.strip_prefix(is_blank).unwrap_or(content),
            None => content,
        };
        result.push_str(content);
        let line_end = after.chars().next().map_or(0, char::len_utf8);
        result.push_str(&after[..line_end]);
        rest = &after[line_end..];
    }
    result.truncate(result.trim_end_matches(is_space).len());
    result
}

/// The tags that `comment-parser` finds in a comment that `eslint-plugin-import-x` has cleaned up.
fn comment_parser_tags(text: &str) -> Vec<DocTag> {
    let lines = text.split('\n').map(trim).filter(|line| !matches!(*line, "" | "*"));
    // `**` keeps its second star
    let lines =
        lines.map(|line| line.strip_prefix('*').unwrap_or(line).trim_start_matches(is_space));
    let mut tags: Vec<Vec<&str>> = vec![];
    let mut is_code = false;
    for line in lines {
        let starts_tag = line.strip_prefix('@').is_some_and(|rest| {
            let title = rest.split(is_space).next().unwrap_or_default();
            !title.is_empty() && !title.contains('/')
        });
        if starts_tag && !is_code {
            tags.push(vec![line]);
        } else if let Some(tag) = tags.last_mut() {
            tag.push(line);
        }
        if line.split("```").count() % 2 == 0 {
            is_code = !is_code;
        }
    }
    tags.into_iter().map(|lines| read_tag(&lines)).collect()
}

fn read_tag(lines: &[&str]) -> DocTag {
    let first = lines[0];
    let end = first.find(is_space).unwrap_or(first.len());
    let mut tag = DocTag {
        title: first[1..end].to_string(),
        name: String::new(),
        description: String::new(),
    };
    let mut lines: Vec<&str> = lines.to_vec();
    lines[0] = first[end..].trim_start_matches(is_space);
    // A type or a name with an open bracket ends the tag here
    let Some(name_line) = skip_type(&mut lines) else { return tag };
    let source = lines[name_line].trim_start_matches(is_space);
    let Some((name, length)) = read_name(source) else { return tag };
    tag.name = name;
    lines[name_line] = source[length..].trim_start_matches(is_space);
    let description: Vec<&str> =
        lines.iter().map(|line| trim(line)).filter(|line| !line.is_empty()).collect();
    tag.description = description.join(" ");
    if !tag.name.is_empty() && matches!(tag.title.as_str(), "deprecated" | "module") {
        // These two have no name, so the original puts it back
        tag.description = format!("{} {}", tag.name, tag.description);
    }
    tag
}

/// Removes `{type}` from the lines.
///
/// @returns The line that holds the name, or `None` for braces that never close.
fn skip_type(lines: &mut [&str]) -> Option<usize> {
    let Some(start) = lines.iter().position(|line| !trim(line).is_empty()) else { return Some(0) };
    if !lines[start].starts_with('{') {
        return Some(0);
    }
    let mut depth = 0;
    let mut length = 0;
    for index in start..lines.len() {
        let line = lines[index];
        for (at, char) in line.char_indices() {
            match char {
                '{' => depth += 1,
                '}' => depth -= 1,
                _ => {}
            }
            length += usize::from(!is_space(char));
            if depth == 0 {
                lines[index] = line[at + char.len_utf8()..].trim_start_matches(is_space);
                // After `{}`, the name does not come from the next line
                if length == 2 {
                    return Some(index);
                }
                let next = (index..lines.len()).find(|index| !trim(lines[*index]).is_empty());
                return Some(next.unwrap_or(lines.len() - 1));
            }
        }
        lines[index] = "";
    }
    None
}

/// Length of the name at the start of a text. Spaces in brackets belong to it.
///
/// @returns `None` if a bracket or a quote stays open.
fn scan_name(source: &str, skips_quotes: bool) -> Option<usize> {
    let mut depth = 0;
    let mut quote = None;
    let mut end = source.len();
    for (at, char) in source.char_indices() {
        if depth == 0 && is_space(char) {
            end = at;
            break;
        }
        match char {
            char if quote.is_some() => {
                if quote == Some(char) {
                    quote = None;
                }
            }
            '"' | '\'' | '`' if skips_quotes && depth > 0 => quote = Some(char),
            '[' => depth += 1,
            ']' => depth -= 1,
            _ => {}
        }
    }
    (depth == 0 && quote.is_none()).then_some(end)
}

/// Length of a text such as `'['` that a space or the end of the line follows.
fn quoted_name(source: &str) -> Option<usize> {
    let quote = source.chars().next().filter(|char| matches!(char, '\'' | '`'))?;
    let mut ends = source.match_indices(quote).map(|(at, _)| at + 1).skip(1);
    ends.find(|end| source[*end..].chars().next().is_none_or(is_space))
}

/// Reads the name at the start of a text, and its length.
fn read_name(source: &str) -> Option<(String, usize)> {
    let quotes = source.split('"').count();
    if source.starts_with('"') && quotes % 2 == 1 {
        let name = source.split('"').nth(1).unwrap_or_default();
        return Some((name.to_string(), name.len() + 2));
    }
    // Brackets in a text do not count, unless that leaves some of them open
    let end = scan_name(source, true)
        .or_else(|| scan_name(source, false))
        .or_else(|| quoted_name(source))?;
    let token = &source[..end];
    if let Some(name) = token.strip_prefix('[').and_then(|token| token.strip_suffix(']')) {
        let (name, default) = name
            .split_once('=')
            .map_or((name, None), |(name, default)| (name, Some(trim(default))));
        let is_wrong = trim(name).is_empty()
            || default.is_some_and(|default| default.is_empty() || has_bare_equal(default));
        return (!is_wrong).then(|| (trim(name).to_string(), end));
    }
    // `=>` belongs to the name
    let mut signs = token.match_indices('=').map(|(at, _)| at);
    let Some(sign) = signs.find(|at| !token[at + 1..].starts_with('>')) else {
        return Some((token.to_string(), end));
    };
    let (before, after) = (&token[..sign], &token[sign + 1..]);
    if before.is_empty() || after.is_empty() {
        return None;
    }
    if !starts_with_identifier(token) {
        return Some((token.to_string(), end));
    }
    (!has_bare_equal(after)).then(|| (before.to_string(), end))
}

/// Whether an identifier, which can hold dots, stands right in front of the first `=`.
fn starts_with_identifier(name: &str) -> bool {
    let word = name.split('=').next().unwrap_or_default();
    word.starts_with(|char| char == '.' || is_identifier_start(char))
        && word.chars().all(|char| char == '.' || is_identifier_part(char))
}

/// Whether a text has an `=` outside of quotes that is no part of `=>` or a comparison.
fn has_bare_equal(text: &str) -> bool {
    let mut plain = String::new();
    let mut rest = text;
    while let Some(at) = rest.find(['"', '\'', '`']) {
        plain.push_str(&rest[..at]);
        let quoted = &rest[at..];
        // A quote that nothing closes is a character like any other
        let end = quoted[1..].find(&quoted[..1]).map_or(0, |end| end + 1);
        plain.push_str(if end == 0 { &quoted[..1] } else { "" });
        rest = &quoted[end + 1..];
    }
    plain.push_str(rest);
    plain.match_indices('=').any(|(at, _)| {
        !plain[..at].ends_with(['=', '!', '<', '>']) && !plain[at + 1..].starts_with(['=', '>'])
    })
}

#[test]
fn doc_comments_have_the_tags_that_the_libraries_read() {
    crate::eslint_parity::port_cases::test("import_doc");
}
