//! Regular expressions from rule options, with the meaning they have in JavaScript.
//!
//! The `regex` crate has no lookahead and no back references, and its `\w` and `\d` match more than
//! ASCII. A config that ESLint accepts could fail or match other names there.

use std::{cell::Cell, fmt, ops::Range};

use oxc_allocator::Allocator;
use oxc_regular_expression::{
    LiteralParser, Options,
    ast::{CapturingGroup, Character, CharacterKind, NamedReference},
    visit::{Visit, walk},
};
use oxc_span::Span;
use serde::Deserialize;

use super::js_text::{half_of, may_have_halves, units};

/// A compiled pattern. It works like `new RegExp(pattern, flags)`.
#[derive(Debug, Clone)]
pub struct EcmaRegex {
    /// In a box, because enums of rules hold this next to small variants.
    regex: Box<regress::Regex>,
    /// The flag `u` or `v`. Without it, an emoji is two characters.
    is_unicode: bool,
    /// The flag `g` or `y`. `test` then continues after the last match.
    is_stateful: bool,
    /// The flag `y`. A match has to start where the search starts.
    is_sticky: bool,
    /// The pattern names half of an emoji, which `regress` cannot look for in UTF-8 text.
    names_half: bool,
}

impl EcmaRegex {
    /// # Errors
    /// Returns the reason if JavaScript would throw a `SyntaxError` for this pattern.
    pub fn new(pattern: &str, flags: &str) -> Result<Self, String> {
        let invalid = |error: &dyn fmt::Display| {
            format!("Invalid regular expression: /{pattern}/{flags}: {error}")
        };
        // `regress` accepts some patterns that JavaScript does not, such as `\b*`
        let allocator = Allocator::default();
        let parsed = LiteralParser::new(&allocator, pattern, Some(flags), Options::default())
            .parse()
            .map_err(|error| invalid(&error))?;

        let mut halves = Halves(false);
        halves.visit_pattern(&parsed);
        let names_half = halves.0;
        let is_unicode = flags.contains(['u', 'v']);
        let regex = if is_unicode {
            let mut flags = regress::Flags::from(flags);
            // `regress` does not know that `v` also means what `u` does
            flags.unicode = true;
            regress::Regex::with_flags(pattern, flags)
        } else {
            let mut rewriter = Rewriter::default();
            rewriter.visit_pattern(&parsed);
            regress::Regex::from_unicode(rewriter.rewrite(pattern).into_iter(), flags)
        }
        .map_err(|error| invalid(&error))?;
        Ok(Self {
            regex: Box::new(regex),
            is_unicode,
            is_stateful: flags.contains(['g', 'y']),
            is_sticky: flags.contains('y'),
            names_half,
        })
    }

    /// `regex.test(text)` of a regular expression that nothing used before.
    pub fn is_match(&self, text: &str) -> bool {
        self.find(text).is_some()
    }

    /// Byte range of the first match, for originals that cut it out with `text.replace(regex, "")`.
    pub fn find(&self, text: &str) -> Option<Range<usize>> {
        let has_astral = || text.bytes().any(|byte| byte >= 0xF0);
        let is_plain = !self.is_sticky && !self.names_half;
        if is_plain && if self.is_unicode { !may_have_halves(text) } else { !has_astral() } {
            return self.regex.find(text).map(|found| found.range());
        }
        let found = self.find_units(&units(text), 0)?;
        // A match can start or end in the middle of an emoji, which no byte range can name
        let to_byte = |index: usize| {
            let mut left = index;
            text.char_indices()
                .find(|(_, char)| {
                    let length = if half_of(*char).is_some() { 1 } else { char.len_utf16() };
                    let is_here = left < length;
                    left = left.saturating_sub(length);
                    is_here
                })
                .map_or(text.len(), |(at, _)| at)
        };
        Some(to_byte(found.start)..to_byte(found.end))
    }

    /// `regex.test(text)` of one `RegExp` object that tests several texts.
    ///
    /// @param `last_index` - The `lastIndex` of the object, which starts at zero. Only the flags
    /// `g` and `y` use it.
    pub fn test(&self, text: &str, last_index: &Cell<usize>) -> bool {
        if self.is_stateful {
            self.test_units(&units(text), last_index)
        } else {
            self.is_match(text)
        }
    }

    /// Same as [`Self::test`] for text that can hold half an emoji.
    pub fn test_units(&self, units: &[u16], last_index: &Cell<usize>) -> bool {
        let start = if self.is_stateful { last_index.get() } else { 0 };
        let found = self.find_units(units, start);
        last_index.set(found.as_ref().map_or(0, |found| found.end));
        found.is_some()
    }

    /// The first match from `start` on. All indexes count UTF-16 units.
    fn find_units(&self, units: &[u16], mut start: usize) -> Option<Range<usize>> {
        if start > units.len() {
            return None;
        }
        // An index between the halves of an emoji means the emoji
        if self.is_unicode
            && start > 0
            && char::decode_utf16(units[start - 1..].iter().copied().take(2))
                .next()
                .is_some_and(|char| char.is_ok_and(|char| char.len_utf16() == 2))
        {
            start -= 1;
        }
        let found = if self.is_unicode {
            self.regex.find_from_utf16(units, start).next()
        } else {
            self.regex.find_from_ucs2(units, start).next()
        }?;
        (!self.is_sticky || found.start() == start).then(|| found.range())
    }
}

/// Whether a character of the pattern is half a surrogate pair.
struct Halves(bool);

impl Visit<'_> for Halves {
    fn visit_character(&mut self, it: &Character) {
        self.0 |= (0xD800..0xE000).contains(&it.value);
    }
}

/// Changes a pattern without the flag `u` where `regress` reads it in another way.
///
/// The result is a list of UTF-16 units, except for the names of groups. `regress` takes a character
/// of two units in a name for a mistake.
#[derive(Default)]
struct Rewriter {
    /// Places in the pattern with their new text, in order.
    edits: Vec<(Span, Vec<u32>)>,
}

impl Rewriter {
    fn rewrite(self, pattern: &str) -> Vec<u32> {
        let mut rewritten = Vec::with_capacity(pattern.len());
        let mut end = 0;
        for (span, text) in self.edits {
            rewritten.extend(pattern[end..span.start as usize].encode_utf16().map(u32::from));
            rewritten.extend(text);
            end = span.end as usize;
        }
        rewritten.extend(pattern[end..].encode_utf16().map(u32::from));
        rewritten
    }

    fn edit(&mut self, span: Span, text: &str) {
        self.edits.push((span, text.chars().map(u32::from).collect()));
    }
}

impl<'a> Visit<'a> for Rewriter {
    fn visit_character(&mut self, it: &Character) {
        let text = match it.kind {
            // `\c` without a letter is a backslash and a `c`. A `C` in its place would be an escape
            _ if it.value == u32::from('\\') && it.span.size() == 1 => vec![it.value; 2],
            // `\u{1F600}` is a `u` and some more characters
            CharacterKind::Identifier if it.value == u32::from('u') => vec![it.value],
            // Two escapes for the halves of an emoji stay two characters
            CharacterKind::UnicodeEscape if (0xD800..0xE000).contains(&it.value) => vec![it.value],
            _ => return,
        };
        self.edits.push((it.span, text));
    }

    fn visit_capturing_group(&mut self, it: &CapturingGroup<'a>) {
        if let Some(name) = it.name {
            self.edit(Span::new(it.span.start, it.body.span.start), &format!("(?<{name}>"));
        }
        walk::walk_capturing_group(self, it);
    }

    fn visit_named_reference(&mut self, it: &NamedReference<'a>) {
        self.edit(it.span, &format!(r"\k<{}>", it.name));
    }
}

/// The pattern that matches exactly this text, like the package `escape-string-regexp`.
///
/// Rules call it for words from their options, before they build a pattern around them.
pub fn escape_pattern(text: &str) -> String {
    let mut pattern = String::with_capacity(text.len());
    for char in text.chars() {
        match char {
            '|' | '\\' | '{' | '}' | '(' | ')' | '[' | ']' | '^' | '$' | '+' | '*' | '?' | '.' => {
                pattern.push('\\');
                pattern.push(char);
            }
            '-' => pattern.push_str(r"\x2d"),
            _ => pattern.push(char),
        }
    }
    pattern
}

/// Reads an optional pattern with the `u` flag, for `#[serde(deserialize_with)]`.
///
/// An empty pattern counts as missing, because the originals test options such as `ignorePattern`
/// for a truthy value.
pub fn deserialize_pattern<'de, D>(deserializer: D) -> Result<Option<EcmaRegex>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let pattern = String::deserialize(deserializer)?;
    if pattern.is_empty() {
        return Ok(None);
    }
    EcmaRegex::new(&pattern, "u").map(Some).map_err(serde::de::Error::custom)
}

/// `String(new RegExp(pattern))`.
pub fn regex_text(pattern: &str) -> String {
    format!("/{}/", regex_source(pattern))
}

/// `new RegExp(pattern).source`, where slashes and line breaks have a backslash.
///
/// `utils/static_value.rs` calls it for each regular expression that it evaluates.
pub fn regex_source(pattern: &str) -> String {
    if pattern.is_empty() {
        return "(?:)".to_string();
    }
    let mut source = String::with_capacity(pattern.len());
    let mut is_in_class = false;
    let mut chars = pattern.chars();
    while let Some(char) = chars.next() {
        let is_escaped = char == '\\';
        let char = if is_escaped {
            source.push(char);
            let Some(next) = chars.next() else { break };
            next
        } else {
            char
        };
        let line_break = match char {
            '\n' => Some("n"),
            '\r' => Some("r"),
            '\u{2028}' => Some("u2028"),
            '\u{2029}' => Some("u2029"),
            _ => None,
        };
        // One backslash is enough for these
        if !is_escaped && (line_break.is_some() || (char == '/' && !is_in_class)) {
            source.push('\\');
        }
        match line_break {
            Some(name) => source.push_str(name),
            None => source.push(char),
        }
        if !is_escaped {
            is_in_class = char != ']' && (is_in_class || char == '[');
        }
    }
    source
}

#[test]
fn test() {
    crate::eslint_parity::port_cases::test("ecma_regex");
}
