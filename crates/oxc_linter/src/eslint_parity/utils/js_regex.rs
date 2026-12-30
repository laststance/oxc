use lazy_regex::Regex;
use serde::{Deserialize, de::Error};

const WHITESPACE: &str = r"\t\n\x0B\x0C\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}";

/// Compiles a pattern from a config so that it matches what it matches in JavaScript.
///
/// Options such as `ignorePattern` hold JavaScript patterns, which ESLint compiles with the `u`
/// flag. The same text means something else in the `regex` crate. There, `\w` matches Japanese
/// text and `.` matches a carriage return.
///
/// # Errors
/// Fails for lookaround and backreferences, which the `regex` crate does not support.
pub fn js_regex(pattern: &str) -> Result<Regex, lazy_regex::regex::Error> {
    let mut rust = String::with_capacity(pattern.len() + 16);
    let mut chars = pattern.chars().peekable();
    let mut in_class = false;
    while let Some(char) = chars.next() {
        match char {
            '\\' => match chars.next() {
                Some('d') => rust.push_str("[0-9]"),
                Some('D') => rust.push_str("[^0-9]"),
                Some('w') => rust.push_str("[0-9A-Za-z_]"),
                Some('W') => rust.push_str("[^0-9A-Za-z_]"),
                Some('s') => rust.extend(["[", WHITESPACE, "]"]),
                Some('S') => rust.extend(["[^", WHITESPACE, "]"]),
                Some('b') if in_class => rust.push_str(r"\x08"),
                Some('b') => rust.push_str(r"(?-u:\b)"),
                Some(other) => rust.extend(['\\', other]),
                None => rust.push('\\'),
            },
            '.' if !in_class => rust.push_str(r"[^\n\r\u{2028}\u{2029}]"),
            '[' if !in_class => {
                in_class = true;
                rust.push('[');
                if chars.next_if_eq(&'^').is_some() {
                    rust.push('^');
                    // `[^]` matches any character in JavaScript
                    if chars.next_if_eq(&']').is_some() {
                        rust.truncate(rust.len() - 2);
                        rust.push_str("(?s:.)");
                        in_class = false;
                    }
                }
            }
            ']' => {
                in_class = false;
                rust.push(']');
            }
            // These start a nested class or a set operation in the `regex` crate only
            '[' | '&' | '~' if in_class => rust.extend(['\\', char]),
            _ => rust.push(char),
        }
    }
    Regex::new(&rust)
}

/// Reads an optional pattern with [`js_regex`], for `#[serde(deserialize_with)]`.
pub fn deserialize_js_regex<'de, D>(deserializer: D) -> Result<Option<Regex>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    // An empty pattern is falsy in JavaScript, so the originals treat it like a missing one
    let pattern = String::deserialize(deserializer)?;
    if pattern.is_empty() {
        return Ok(None);
    }
    js_regex(&pattern).map(Some).map_err(D::Error::custom)
}

#[test]
fn matches_what_javascript_matches() {
    let matches = |pattern: &str, text: &str| js_regex(pattern).unwrap().is_match(text);
    assert!(!matches(r"\w", "あ"));
    assert!(matches(r"[^\w]", "あ"));
    assert!(!matches(r"\d", "٣"));
    assert!(matches(r"\s", "\u{feff}"));
    assert!(matches(r"\bあ", "aあ"));
    assert!(!matches(r"a.b", "a\rb"));
    assert!(matches(r"a[^]b", "a\nb"));
    assert!(matches(r"[[&&]x", "&x"));
    assert!(matches(r"a\/b", "a/b"));
    assert!(js_regex(r"a(?=b)").is_err());
}
