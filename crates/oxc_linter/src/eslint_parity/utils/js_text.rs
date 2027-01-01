//! Text as JavaScript holds it, and as the parser of an original reads it.
//!
//! A JavaScript string is a list of UTF-16 units, so it can hold half an emoji. In the text of
//! this module, one of the 2048 characters from U+10F000 on stands for such a half. A rule can put
//! one into a message.

use cow_utils::CowUtils;

use std::{borrow::Cow, cmp::Ordering, fmt::Write};

use oxc_allocator::Allocator;
use oxc_ast::{
    AstKind,
    ast::{JSXText, StringLiteral},
};
use oxc_parser::Source;
use oxc_semantic::Semantic;
use oxc_span::{SourceType, Span};
use oxc_str::JSStr;
use oxc_syntax::xml_entities::XML_ENTITIES;
use oxc_type_aware::core::stringutil::{decode_js_string_rune, encode_js_string_rune};

use crate::{context::LintContext, eslint_parity::source_code::is_whitespace};

/// `text.toLowerCase() === wanted`.
///
/// Rules that look for a name ask it for every name or string of the file, and ASCII text needs no
/// copy for it.
pub fn is_lower_case_of(wanted: &str, text: &str) -> bool {
    if text.is_ascii() {
        return wanted.len() == text.len()
            && wanted
                .bytes()
                .zip(text.bytes())
                .all(|(one, other)| one == other.to_ascii_lowercase());
    }
    text.cow_to_lowercase() == wanted
}

/// Whether an ASCII text holds an ASCII word, in upper or lower case.
///
/// Rules call it in front of a regular expression that looks for the word, which takes longer.
pub fn contains_ignoring_case(text: &str, word: &str) -> bool {
    let (text, word) = (text.as_bytes(), word.as_bytes());
    let Some(first) = word.first() else { return true };
    memchr::memchr2_iter(first.to_ascii_lowercase(), first.to_ascii_uppercase(), text).any(|at| {
        text.get(at..at + word.len()).is_some_and(|found| found.eq_ignore_ascii_case(word))
    })
}

/// The first character that stands for half an emoji. Unicode gives these no meaning.
const HALVES: u32 = 0x0010_F000;

/// Which half of an emoji the character stands for, as a UTF-16 unit.
pub fn half_of(char: char) -> Option<u16> {
    let half = u32::from(char).checked_sub(HALVES).filter(|half| *half < 0x800)?;
    u16::try_from(0xD800 + half).ok()
}

/// The UTF-16 units of a text.
pub fn units(text: &str) -> Vec<u16> {
    let mut units = Vec::with_capacity(text.len());
    for char in text.chars() {
        match half_of(char) {
            Some(half) => units.push(half),
            None => units.extend_from_slice(char.encode_utf16(&mut [0; 2])),
        }
    }
    units
}

/// The UTF-16 units of a text, each as a character.
///
/// A port calls it if its original goes through a text by these units, and cuts an emoji in two.
pub fn unit_chars(text: &str) -> Vec<char> {
    let to_char = |unit: u16| {
        let unit = u32::from(unit);
        char::from_u32(unit).or_else(|| char::from_u32(HALVES + unit - 0xD800))
    };
    units(text).into_iter().filter_map(to_char).collect()
}

/// The text of UTF-16 units.
pub fn from_units(units: impl IntoIterator<Item = u16>) -> String {
    char::decode_utf16(units)
        .map(|char| {
            char.unwrap_or_else(|half| {
                let half = u32::from(half.unpaired_surrogate()) - 0xD800;
                char::from_u32(HALVES + half).unwrap_or(char::REPLACEMENT_CHARACTER)
            })
        })
        .collect()
}

/// Whether the text can hold half an emoji, which hardly any text does.
pub fn may_have_halves(text: &str) -> bool {
    // All characters that stand for a half start with this byte
    memchr::memchr(0xF4, text.as_bytes()).is_some()
}

/// The text as a message shows it, with the number of each half of an emoji, such as `\ud83d`.
///
/// `show_halves` calls it for every report, so a rule can quote any text of this module.
/// `JSStr::display` writes the same.
pub fn with_numbers_of_halves(text: &str) -> Cow<'_, str> {
    if !may_have_halves(text) {
        return Cow::Borrowed(text);
    }
    let mut shown = String::with_capacity(text.len() + 2);
    for char in text.chars() {
        match half_of(char) {
            Some(half) => write!(shown, "\\u{half:04x}").unwrap(),
            None => shown.push(char),
        }
    }
    Cow::Owned(shown)
}

/// The text as a file holds it, with U+FFFD for each half of an emoji.
pub fn without_halves(text: &str) -> Cow<'_, str> {
    if !may_have_halves(text) {
        return Cow::Borrowed(text);
    }
    let whole = |char| if half_of(char).is_some() { char::REPLACEMENT_CHARACTER } else { char };
    Cow::Owned(text.chars().map(whole).collect())
}

/// The text of a string in the AST.
pub fn js_text(value: JSStr<'_>) -> Cow<'_, str> {
    value.as_str().map_or_else(|| Cow::Owned(from_units(value.encode_utf16())), Cow::Borrowed)
}

/// `JSON.stringify(text)`, which writes the number of each half of an emoji.
pub fn json_text(text: &str) -> String {
    with_numbers_of_halves(&serde_json::Value::from(text).to_string()).into_owned()
}

/// [`js_text`] for as long as the AST lives.
pub fn js_text_in<'a>(value: JSStr<'a>, ctx: &LintContext<'a>) -> &'a str {
    value.as_str().unwrap_or_else(|| ctx.allocator().alloc_str(&js_text(value)))
}

/// A text that the TypeScript checker holds, which has three other characters for half an emoji.
pub fn from_typescript(text: &str) -> Cow<'_, str> {
    // Each of the three is one of the 32 from U+FDD0 on
    if !text.contains(|char| ('\u{FDD0}'..='\u{FDEF}').contains(&char)) {
        return Cow::Borrowed(text);
    }
    let mut halves = String::with_capacity(text.len());
    let mut rest = text;
    while !rest.is_empty() {
        let (code, size) = decode_js_string_rune(rest);
        // `char` holds every code but the ones of a half
        halves.extend(char::from_u32(code).or_else(|| char::from_u32(HALVES + code - 0xD800)));
        rest = &rest[size..];
    }
    Cow::Owned(halves)
}

/// The text as the TypeScript checker holds it, to ask it for a name.
pub fn to_typescript(text: &str) -> Cow<'_, str> {
    if !may_have_halves(text) {
        return Cow::Borrowed(text);
    }
    let encode = |char| encode_js_string_rune(half_of(char).map_or(char.into(), u32::from));
    Cow::Owned(text.chars().map(encode).collect())
}

/// `text.trim()`.
pub fn js_trim(text: &str) -> &str {
    text.trim_matches(is_whitespace)
}

/// What `node.value` is for a string literal in ESTree. Only a JSX attribute has entities.
pub fn literal_value<'a>(literal: &StringLiteral<'a>, semantic: &Semantic<'_>) -> Cow<'a, str> {
    if matches!(semantic.nodes().parent_kind(literal.node_id.get()), AstKind::JSXAttribute(_)) {
        jsx_attribute_text(literal, semantic)
    } else {
        js_text(literal.value)
    }
}

/// The value of a JSX attribute string. Oxc keeps entities such as `&amp;` as written.
pub fn jsx_attribute_text<'a>(
    literal: &StringLiteral<'a>,
    semantic: &Semantic<'_>,
) -> Cow<'a, str> {
    let is_typescript = semantic.source_type().is_typescript();
    let (span, source_text) = (literal.span, semantic.source_text());
    match js_text(literal.value) {
        Cow::Borrowed(text) => decode_jsx_attribute(text, span, source_text, is_typescript),
        Cow::Owned(text) => {
            Cow::Owned(decode_jsx_attribute(&text, span, source_text, is_typescript).into_owned())
        }
    }
}

/// [`jsx_attribute_text`] for the views of the file that hold no Oxc node.
///
/// @param `value` - What stands between the quotes.
/// @param `span` - The string with its quotes.
pub fn decode_jsx_attribute<'t>(
    value: &'t str,
    span: Span,
    source_text: &str,
    is_typescript: bool,
) -> Cow<'t, str> {
    // TypeScript only looks for such a string right behind the `=`. It reads the one of `a= "\n"` like any
    // other string of JavaScript, with a line break in it
    if is_typescript
        && value.contains('\\')
        && !source_text[..span.start as usize].ends_with('=')
        && let Some(text) = string_value(span.source_text(source_text))
    {
        return Cow::Owned(decode_jsx(&text, false, true).into_owned());
    }
    decode_jsx(value, false, is_typescript)
}

/// What a string means in JavaScript, given with its quotes.
fn string_value(raw: &str) -> Option<String> {
    let allocator = Allocator::default();
    // A string at the start of a file is a directive
    let parsed = Source::from_str(raw, SourceType::cjs(), &allocator).parse();
    let directive = parsed.program.directives.first()?;
    Some(js_text(directive.expression.value).into_owned())
}

/// The value of the text between JSX tags.
pub fn jsx_child_text<'a>(text: &JSXText<'a>, semantic: &Semantic<'_>) -> Cow<'a, str> {
    decode_jsx(text.value.as_str(), true, semantic.source_type().is_typescript())
}

/// Replaces entities the way the parser of the original does, which depends on the file type:
/// `acorn-jsx` reads JavaScript, `typescript-estree` reads TypeScript.
///
/// @param `is_child` - Whether the text stands between tags. `acorn-jsx` changes line breaks there.
pub fn decode_jsx(raw: &str, is_child: bool, is_typescript: bool) -> Cow<'_, str> {
    let has_break = is_child && !is_typescript && raw.contains("\r\n");
    if !has_break && !raw.contains('&') {
        return Cow::Borrowed(raw);
    }
    let raw = if has_break { raw.cow_replace("\r\n", "\n") } else { Cow::Borrowed(raw) };
    let mut decoded = Vec::with_capacity(raw.len());
    let mut rest = raw.as_ref();
    while let Some(at) = rest.find('&') {
        decoded.extend(units(&rest[..at]));
        rest = &rest[at + 1..];
        let entity = rest
            .split_once(';')
            // `acorn-jsx` gives up after ten characters
            .filter(|(name, _)| is_typescript || name.encode_utf16().count() < 10)
            .and_then(|(name, after)| Some((entity(name, is_typescript)?, after)));
        if let Some((entity, after)) = entity {
            decoded.extend(entity);
            rest = after;
        } else {
            decoded.push(u16::from(b'&'));
        }
    }
    decoded.extend(units(rest));
    Cow::Owned(from_units(decoded))
}

/// What stands for `&name;`.
fn entity(name: &str, is_typescript: bool) -> Option<Vec<u16>> {
    let Some(number) = name.strip_prefix('#') else {
        let text = match name {
            // Both parsers look the name up in a plain object, which inherits these
            "constructor" => "function Object() { [native code] }".to_string(),
            "hasOwnProperty"
            | "isPrototypeOf"
            | "propertyIsEnumerable"
            | "toLocaleString"
            | "toString"
            | "valueOf" => format!("function {name}() {{ [native code] }}"),
            "__proto__" if !is_typescript => "[object Object]".to_string(),
            _ => XML_ENTITIES.get(name)?.to_string(),
        };
        return Some(units(&text));
    };
    let (digits, radix) = number.strip_prefix('x').map_or((number, 10), |digits| (digits, 16));
    if !digits.chars().all(|digit| digit.is_digit(radix)) {
        return None;
    }
    let code = u32::from_str_radix(digits, radix).ok()?;
    match char::from_u32(code) {
        // Half an emoji, or `String.fromCharCode`, which keeps the low 16 bits
        #[expect(clippy::cast_possible_truncation, reason = "this is what JavaScript does")]
        _ if !is_typescript || (0xD800..0xE000).contains(&code) => Some(vec![code as u16]),
        char => Some(units(&char?.to_string())),
    }
}

/// Compares two texts the way `<` does in JavaScript, by UTF-16 units.
pub fn compare_text(a: &str, b: &str) -> Ordering {
    if a.is_ascii() || b.is_ascii() { a.cmp(b) } else { units(a).cmp(&units(b)) }
}

#[cfg(test)]
mod test {
    use std::cmp::Ordering;

    use super::{
        compare_text, decode_jsx, from_typescript, from_units, to_typescript, units,
        with_numbers_of_halves, without_halves,
    };

    /// Expected values are what `espree` and `@typescript-eslint/parser` give for the same text.
    #[test]
    fn entities_mean_what_the_parser_of_the_file_type_makes_of_them() {
        let cases = [
            // Raw text, value in JavaScript, value in TypeScript
            ("a &amp; b", "a & b", "a & b"),
            ("&#65;&#x41;", "AA", "AA"),
            ("&#1114112;", "\0", "&#1114112;"),
            ("&#x110000;", "\0", "&#x110000;"),
            ("&#x10FFFF;", "\u{FFFF}", "\u{10FFFF}"),
            ("&#128512;", "\u{F600}", "😀"),
            ("&#0000000065;", "&#0000000065;", "A"),
            ("&#55357;&#56832;", "😀", "😀"),
            (
                "&toString;",
                "function toString() { [native code] }",
                "function toString() { [native code] }",
            ),
            ("&__proto__;", "[object Object]", "&__proto__;"),
            ("&foo; &#; &#xG; &", "&foo; &#; &#xG; &", "&foo; &#; &#xG; &"),
        ];
        for (raw, javascript, typescript) in cases {
            assert_eq!(decode_jsx(raw, false, false), javascript, "{raw} in JavaScript");
            assert_eq!(decode_jsx(raw, false, true), typescript, "{raw} in TypeScript");
        }
    }

    #[test]
    fn only_text_between_tags_in_javascript_loses_the_carriage_return() {
        assert_eq!(decode_jsx("a\r\nb", true, false), "a\nb");
        assert_eq!(decode_jsx("a\r\nb", false, false), "a\r\nb");
        assert_eq!(decode_jsx("a\r\nb", true, true), "a\r\nb");
    }

    #[test]
    fn half_an_emoji_survives_the_way_through_a_text() {
        let halves = vec![0xDE00, 0x61, 0xD83D, 0xD83D, 0xDE00];
        let text = from_units(halves.clone());
        assert_eq!(units(&text), halves);
        assert_eq!(from_typescript(&to_typescript(&text)), text);
    }

    #[test]
    fn a_message_shows_the_number_of_half_an_emoji_and_leaves_whole_ones() {
        let text = from_units([0x61, 0xD83D, 0xD83D, 0xDE00, 0xDC00]);
        assert_eq!(with_numbers_of_halves(&text), "a\\ud83d😀\\udc00");
        assert_eq!(without_halves(&text), "a\u{FFFD}😀\u{FFFD}");
        assert_eq!(with_numbers_of_halves("\u{10FFFF}"), "\u{10FFFF}");
    }

    #[test]
    fn half_an_emoji_sorts_by_its_utf_16_unit() {
        // In JavaScript, `"\ud800" < "\ud83d\ude00"` and `"\ud800" < "\ue000"`
        let half = from_units([0xD800]);
        assert_eq!(compare_text(&half, "😀"), Ordering::Less);
        assert_eq!(compare_text(&half, "\u{E000}"), Ordering::Less);
        assert_eq!(compare_text(&half, "z"), Ordering::Greater);
    }
}

#[test]
fn test() {
    crate::eslint_parity::port_cases::test("js_text");
}
