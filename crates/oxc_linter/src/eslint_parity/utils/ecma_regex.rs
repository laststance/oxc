//! Regular expressions from rule options, with the meaning they have in JavaScript.
//!
//! The `regex` crate has no lookahead and no back references, and its `\w` and `\d` match more than
//! ASCII. A config that ESLint accepts could fail or match other names there.

use std::{borrow::Cow, cell::Cell, fmt, ops::Range};

use oxc_allocator::Allocator;
use oxc_regular_expression::{
    LiteralParser, Options,
    ast::{
        Character, CharacterClass, CharacterClassContents, CharacterClassEscapeKind, CharacterKind,
        IgnoreGroup, Modifier, UnicodePropertyEscape,
    },
    visit::{Visit, walk},
};
use oxc_span::Span;
use serde::Deserialize;

use super::js_text::{half_of, may_have_halves, units};

/// A compiled pattern. It works like `new RegExp(pattern, flags)`.
#[derive(Debug, Clone)]
pub struct EcmaRegex {
    regex: regress::Regex,
    /// The flag `u` or `v`. Without it, an emoji is two characters.
    is_unicode: bool,
    /// The text has to go through [`canonicalize`] first.
    ignores_case: bool,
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

        let mut facts = Facts::default();
        facts.visit_pattern(&parsed);
        let Facts { names_half, changes_case } = facts;
        let is_unicode = flags.contains(['u', 'v']);
        let mut ignores_case = false;
        let regex = if is_unicode {
            let mut escapes =
                NegatedEscapes { pattern, has_nested_classes: flags.contains('v'), edits: vec![] };
            // Without the flag `i`, they need no other text
            if flags.contains('i') {
                escapes.visit_pattern(&parsed);
            }
            let pattern = escapes.rewrite();
            let mut flags = regress::Flags::from(flags);
            // `regress` does not know that `v` also means what `u` does
            flags.unicode = true;
            regress::Regex::with_flags(&pattern, flags)
        } else {
            // One form of the text cannot serve a part with `(?-i:…)` as well
            let ignores_case_everywhere = flags.contains('i') && !changes_case;
            let mut rewriter =
                Rewriter { ignores_case: ignores_case_everywhere, ..Rewriter::default() };
            rewriter.visit_pattern(&parsed);
            ignores_case = rewriter.ignores_case;
            let mut flags = regress::Flags::from(flags);
            flags.icase &= !ignores_case;
            let units = rewriter.rewrite(pattern);
            regress::Regex::from_unicode(units.into_iter().map(u32::from), flags)
        }
        .map_err(|error| invalid(&error))?;
        Ok(Self {
            regex,
            is_unicode,
            ignores_case,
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
        let is_plain = !self.ignores_case && !self.is_sticky && !self.names_half;
        if is_plain && if self.is_unicode { !may_have_halves(text) } else { !has_astral() } {
            return self.regex.find(text).map(|found| found.range());
        }
        let found = self.find_units(units(text), 0)?;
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
            self.test_units(units(text), last_index)
        } else {
            self.is_match(text)
        }
    }

    /// Same as [`Self::test`] for text that can hold half an emoji.
    pub fn test_units(&self, units: Vec<u16>, last_index: &Cell<usize>) -> bool {
        let start = if self.is_stateful { last_index.get() } else { 0 };
        let found = self.find_units(units, start);
        last_index.set(found.as_ref().map_or(0, |found| found.end));
        found.is_some()
    }

    /// The first match from `start` on. All indexes count UTF-16 units.
    fn find_units(&self, mut units: Vec<u16>, mut start: usize) -> Option<Range<usize>> {
        if start > units.len() {
            return None;
        }
        if self.ignores_case {
            for unit in &mut units {
                *unit = canonicalize(*unit);
            }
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
            self.regex.find_from_utf16(&units, start).next()
        } else {
            self.regex.find_from_ucs2(&units, start).next()
        }?;
        (!self.is_sticky || found.start() == start).then(|| found.range())
    }
}

#[derive(Default)]
struct Facts {
    /// Whether a character of the pattern is half a surrogate pair.
    names_half: bool,
    /// Whether a group turns the flag `i` on or off for its part, such as `(?-i:a)`.
    changes_case: bool,
}

impl<'a> Visit<'a> for Facts {
    fn visit_character(&mut self, it: &Character) {
        self.names_half |= (0xD800..0xE000).contains(&it.value);
    }

    fn visit_ignore_group(&mut self, it: &IgnoreGroup<'a>) {
        if let Some(modifiers) = &it.modifiers {
            self.changes_case |= (modifiers.enabling | modifiers.disabling).contains(Modifier::I);
        }
        walk::walk_ignore_group(self, it);
    }
}

/// `Canonicalize` of the specification for a pattern with the flag `i`, but without `u` or `v`.
///
/// `regress` also maps `ı` and `ſ` to ASCII letters there, and the Kelvin sign in a class.
fn canonicalize(unit: u16) -> u16 {
    let Some(char) = char::from_u32(unit.into()) else { return unit };
    let mut upper = char.to_uppercase();
    match (upper.next(), upper.next()) {
        (Some(upper), None) if char.is_ascii() || !upper.is_ascii() => {
            u16::try_from(u32::from(upper)).unwrap_or(unit)
        }
        _ => unit,
    }
}

/// Finds the negated escapes that `regress` reads in another way with the flags `i` and `u` or `v`.
///
/// `ſ` and the Kelvin sign are word characters there. `regress` puts them into a class with `\W`, and
/// with them `s` and `k`. With `v`, `\P{Lu}` has no letter that is another case of one in `\p{Lu}`.
/// `regress` only reads `[^\p{Lu}]` that way.
struct NegatedEscapes<'p> {
    pattern: &'p str,
    /// The flag `v`.
    has_nested_classes: bool,
    /// Places in the pattern with their new text.
    edits: Vec<(Span, Cow<'static, str>)>,
}

impl<'p> NegatedEscapes<'p> {
    fn rewrite(mut self) -> Cow<'p, str> {
        if self.edits.is_empty() {
            return Cow::Borrowed(self.pattern);
        }
        // A class comes before the classes in it, but `\W` can also stand behind them
        self.edits.sort_unstable_by_key(|(span, _)| span.start);
        let mut rewritten = String::with_capacity(self.pattern.len() * 2);
        let mut end = 0;
        for (span, text) in self.edits {
            rewritten.push_str(&self.pattern[end..span.start as usize]);
            rewritten.push_str(&text);
            end = span.end as usize;
        }
        rewritten.push_str(&self.pattern[end..]);
        Cow::Owned(rewritten)
    }
}

impl<'a> Visit<'a> for NegatedEscapes<'_> {
    fn visit_character_class(&mut self, it: &CharacterClass<'a>) {
        const OTHERS: &str = r"\u{0}-\u{2F}\u{3A}-\u{40}\u{5B}-\u{5E}\u{60}\u{7B}-\u{17E}\u{180}-\u{2129}\u{212B}-\u{10FFFF}";
        for content in &it.body {
            if let CharacterClassContents::CharacterClassEscape(it) = content
                && it.kind == CharacterClassEscapeKind::NegativeW
            {
                // An operator such as `--` takes one operand
                let text = if self.has_nested_classes {
                    Cow::Owned(format!("[{OTHERS}]"))
                } else {
                    Cow::Borrowed(OTHERS)
                };
                self.edits.push((it.span, text));
            }
        }
        walk::walk_character_class(self, it);
    }

    fn visit_unicode_property_escape(&mut self, it: &UnicodePropertyEscape<'a>) {
        if it.negative && self.has_nested_classes {
            let name = &self.pattern[it.span.start as usize + 2..it.span.end as usize];
            self.edits.push((it.span, Cow::Owned(format!(r"[^\p{name}]"))));
        }
    }
}

/// Changes a pattern without the flag `u` where `regress` reads it in another way.
///
/// With `ignores_case`, the result needs no flag `i` for text that is in its canonical form.
#[derive(Default)]
struct Rewriter {
    ignores_case: bool,
    /// Places in the pattern with their new text, in order.
    edits: Vec<(Span, Vec<u16>)>,
    is_in_class: bool,
}

impl Rewriter {
    fn rewrite(self, pattern: &str) -> Vec<u16> {
        let mut rewritten = Vec::with_capacity(pattern.len());
        let mut end = 0;
        for (span, units) in self.edits {
            rewritten.extend(pattern[end..span.start as usize].encode_utf16());
            rewritten.extend(units);
            end = span.end as usize;
        }
        rewritten.extend(pattern[end..].encode_utf16());
        rewritten
    }

    /// Adds the canonical form of each character to a class.
    fn add_other_cases(&mut self, class: &CharacterClass) {
        let mut others: Vec<u16> = Vec::new();
        for content in &class.body {
            match content {
                CharacterClassContents::Character(it) => others.extend(other_case(it.value)),
                CharacterClassContents::CharacterClassRange(it) => {
                    others.extend((it.min.value..=it.max.value).filter_map(other_case));
                }
                // `\w` has both cases already
                _ => {}
            }
        }
        others.sort_unstable();
        others.dedup();
        // As ranges, because a `-` can follow
        let ranges = others.into_iter().flat_map(|unit| [unit, u16::from(b'-'), unit]).collect();
        let start = class.span.start + if class.negative { 2 } else { 1 };
        self.edits.push((Span::empty(start), ranges));
    }
}

/// The canonical form of a character, if it is another one.
fn other_case(value: u32) -> Option<u16> {
    let unit = u16::try_from(value).ok()?;
    let canonical = canonicalize(unit);
    (canonical != unit).then_some(canonical)
}

impl<'a> Visit<'a> for Rewriter {
    fn visit_character(&mut self, it: &Character) {
        // `\c` without a letter is a backslash and a `c`. A `C` in its place would be an escape
        if it.value == u32::from('\\') && it.span.size() == 1 {
            self.edits.push((it.span, vec![u16::from(b'\\'); 2]));
            return;
        }
        let unit = match it.kind {
            // `\u{1F600}` is a `u` and some more characters
            CharacterKind::Identifier if it.value == u32::from('u') => {
                let is_canonical = self.ignores_case && !self.is_in_class;
                Some(u16::from(if is_canonical { b'U' } else { b'u' }))
            }
            // Two escapes for the halves of an emoji stay two characters
            CharacterKind::UnicodeEscape if (0xD800..0xE000).contains(&it.value) => {
                u16::try_from(it.value).ok()
            }
            _ if self.ignores_case && !self.is_in_class => other_case(it.value),
            _ => None,
        };
        if let Some(unit) = unit {
            self.edits.push((it.span, vec![unit]));
        }
    }

    fn visit_character_class(&mut self, it: &CharacterClass<'a>) {
        if self.ignores_case {
            self.add_other_cases(it);
        }
        self.is_in_class = true;
        walk::walk_character_class(self, it);
        self.is_in_class = false;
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
