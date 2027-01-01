//! Port of the class `ConfigCommentParser` in `@eslint/plugin-kit`, for `/* eslint semi: "error" */`.
//!
//! It reads such a comment with the library `levn`, and as JSON if that fails.

use std::borrow::Cow;

use serde_json::{Map, Value, json};

use oxc_ecmascript::StringToNumber;

use super::{
    ecma_regex::EcmaRegex,
    js_date::{parse_date, time_clip},
    js_text::from_units,
    json_error::describe_json_error,
};
use crate::eslint_parity::source_code::is_whitespace;

/// Gives the rules that a comment configures.
///
/// `inline_config.rs` calls it for each block comment of a file.
///
/// @param `comment` - The text between `/*` and `*/`.
///
/// # Returns
/// `None` if the comment does not configure rules, and the text of the error if nobody can read it.
pub fn parse_config_comment(comment: &str) -> Option<Result<Map<String, Value>, String>> {
    let rules = trim(without_justification(comment)).strip_prefix("eslint")?;
    if !rules.is_empty() && !rules.starts_with(is_whitespace) {
        return None;
    }
    let rules = trim(rules);
    if let Some(rules) = parse_loosely(rules)
        && rules.values().all(|rule| is_severity(severity_of(rule)))
    {
        return Some(Ok(rules));
    }
    let json = format!("{{{}}}", with_quotes_and_commas(rules));
    Some(serde_json::from_str(&json).map_err(|error| {
        let error = describe_json_error(&json).unwrap_or_else(|| error.to_string());
        format!("Failed to parse JSON from '{}': {error}", &json[1..json.len() - 1])
    }))
}

/// The first element of a rule's setting, or the setting itself.
pub fn severity_of(rule: &Value) -> &Value {
    match rule {
        Value::Array(parts) => parts.first().unwrap_or(&Value::Null),
        rule => rule,
    }
}

pub fn is_severity(value: &Value) -> bool {
    matches!(value.as_str(), Some("off" | "warn" | "error"))
        || value.as_f64().is_some_and(|value| [0.0, 1.0, 2.0].contains(&value))
}

fn trim(text: &str) -> &str {
    text.trim_matches(is_whitespace)
}

/// Cuts off what follows ` -- `.
fn without_justification(comment: &str) -> &str {
    let is_end = |at: usize| {
        let dashes = comment[at..].trim_start_matches('-');
        comment.len() - at - dashes.len() >= 2
            && dashes.starts_with(is_whitespace)
            && comment[..at].ends_with(is_whitespace)
    };
    comment.match_indices('-').find(|(at, _)| is_end(*at)).map_or(comment, |(at, _)| &comment[..at])
}

/// What the fallback for JSON changes: `a: 2 "b": 2` becomes `"a": 2,"b": 2`.
fn with_quotes_and_commas(rules: &str) -> String {
    let mut quoted = String::with_capacity(rules.len());
    let mut rest = rules;
    while !rest.is_empty() {
        let is_name = |char: char| char.is_ascii_alphanumeric() || matches!(char, '-' | '/');
        let (name, after) = rest.split_at(rest.find(|char| !is_name(char)).unwrap_or(rest.len()));
        if !name.is_empty() && after.starts_with(':') {
            quoted.extend(["\"", name, "\""]);
        } else {
            quoted.push_str(name);
        }
        let next = after.find(is_name).unwrap_or(after.len());
        quoted.push_str(&after[..next]);
        rest = &after[next..];
    }
    // Only the first missing comma
    let gap = quoted.match_indices(|char: char| char == ']' || char.is_ascii_digit()).find_map(
        |(at, _)| {
            let after = &quoted[at + 1..];
            let next = after.trim_start_matches(is_whitespace);
            (next.starts_with('"') && next.len() < after.len())
                .then(|| at + 1..quoted.len() - next.len())
        },
    );
    if let Some(gap) = gap {
        quoted.replace_range(gap, ",");
    }
    quoted
}

/// `levn.parse("Object", text)`, `None` where it throws.
fn parse_loosely(text: &str) -> Option<Map<String, Value>> {
    let mut tokens = Tokens(tokens_of(text));
    let has_braces = tokens.next_is("{");
    let fields = tokens.fields(has_braces)?;
    match fields.into_value()? {
        Value::Object(fields) if tokens.0.is_empty() => Some(fields),
        _ => None,
    }
}

const PUNCTUATION: &str = "[](){}:,";

fn tokens_of(text: &str) -> Vec<&str> {
    let mut tokens = vec![];
    let mut rest = text.trim_start_matches(is_whitespace);
    while let Some(first) = rest.chars().next() {
        let size = match first {
            '"' | '\'' => size_of_quoted(rest, first),
            // A regular expression, with its flags
            '/' => size_of_quoted(rest, first).map(|size| {
                let flags =
                    rest[size..].trim_start_matches(|char: char| char.is_ascii_alphabetic());
                rest.len() - flags.len()
            }),
            // A date
            '#' => {
                let line = rest.split(['\n', '\r', '\u{2028}', '\u{2029}']).next();
                line.and_then(|line| line.rfind('#')).filter(|end| *end > 0).map(|end| end + 1)
            }
            _ => PUNCTUATION.contains(first).then_some(1),
        };
        let size = size.unwrap_or_else(|| {
            let word = rest.split(|char| PUNCTUATION.contains(char)).next().unwrap_or_default();
            word.trim_end_matches(is_whitespace).len()
        });
        tokens.push(&rest[..size]);
        rest = rest[size..].trim_start_matches(is_whitespace);
    }
    tokens.reverse();
    tokens
}

/// Finds the end of a text in quotes. The last quote behind a backslash ends it if no other one does.
fn size_of_quoted(text: &str, quote: char) -> Option<usize> {
    let mut last_escaped = None;
    let mut chars = text.char_indices().skip(1).peekable();
    while let Some((at, char)) = chars.next() {
        if char == quote {
            return Some(at + 1);
        }
        if char == '\\'
            && let Some((at, _)) = chars.next_if(|(_, char)| *char == quote)
        {
            last_escaped = Some(at + 1);
        }
    }
    last_escaped
}

/// What stands in a comment, before anybody looks at the types.
enum Node {
    Text(String),
    List(Vec<Node>),
    Fields(Vec<(String, Node)>),
}

/// The tokens that are left, the next one at the end.
struct Tokens<'t>(Vec<&'t str>);

impl Tokens<'_> {
    fn next_is(&self, token: &str) -> bool {
        self.0.last() == Some(&token)
    }

    fn eat(&mut self, token: &str) -> Option<()> {
        self.0.pop_if(|next| *next == token).map(|_| ())
    }

    /// Joins all tokens in front of one of `ends`.
    fn text(&mut self, ends: &[&str]) -> String {
        let mut text = String::new();
        while let Some(token) = self.0.pop_if(|token| !ends.contains(token)) {
            text.push_str(token);
        }
        text
    }

    fn element(&mut self, end: &str) -> Option<Node> {
        match self.0.last() {
            Some(&"[") => self.list("[", "]"),
            Some(&"(") => self.list("(", ")"),
            Some(&"{") => self.fields(true),
            _ => Some(Node::Text(self.text(&[",", end]))),
        }
    }

    fn list(&mut self, open: &str, close: &str) -> Option<Node> {
        self.eat(open)?;
        let mut elements = vec![];
        while !self.0.is_empty() && !self.next_is(close) {
            elements.push(self.element(close)?);
            self.eat(",");
        }
        self.eat(close)?;
        Some(Node::List(elements))
    }

    fn fields(&mut self, has_braces: bool) -> Option<Node> {
        if has_braces {
            self.eat("{")?;
        }
        let end = if has_braces { "}" } else { "," };
        let mut fields: Vec<(String, Node)> = vec![];
        while !(self.0.is_empty() || has_braces && self.next_is("}")) {
            let key = self.text(&[":"]);
            self.eat(":")?;
            let value = self.element(end)?;
            // `a` and `"a"` are two keys here
            if let Some(known) = fields.iter_mut().find(|(other, _)| *other == key) {
                known.1 = value;
            } else {
                fields.push((key, value));
            }
            self.eat(",");
        }
        if has_braces {
            self.eat("}")?;
        }
        Some(Node::Fields(fields))
    }
}

impl Node {
    /// `levn` picks the first type that fits. `undefined`, `NaN`, a date and a regular expression are
    /// `null` here, because no option takes them.
    ///
    /// # Returns
    /// `None` for a regular expression that JavaScript refuses.
    fn into_value(self) -> Option<Value> {
        Some(match self {
            Self::List(elements) => {
                elements.into_iter().map(Self::into_value).collect::<Option<_>>()?
            }
            Self::Fields(fields) => Value::Object(
                fields
                    .into_iter()
                    .map(|(key, value)| Some((unquote(&key).into_owned(), value.into_value()?)))
                    .collect::<Option<_>>()?,
            ),
            Self::Text(text) => match text.as_str() {
                "undefined" | "null" | "NaN" => Value::Null,
                "true" => Value::Bool(true),
                "false" => Value::Bool(false),
                text => {
                    let number = text.string_to_number();
                    if !number.is_nan() {
                        json!(number)
                    } else if is_date(text) {
                        Value::Null
                    } else if let Some((pattern, flags)) = regular_expression(text) {
                        EcmaRegex::new(pattern, flags).ok()?;
                        Value::Null
                    } else {
                        Value::String(unquote(text).into_owned())
                    }
                }
            },
        })
    }
}

/// Whether `new Date(+date || date)` is a date for the text between `#` and `#`.
fn is_date(text: &str) -> bool {
    let date = text.strip_prefix('#').and_then(|text| text.strip_suffix('#'));
    date.is_some_and(|date| {
        let number = date.string_to_number();
        let is_number = number != 0.0 && !number.is_nan();
        let time = if is_number { time_clip(number) } else { parse_date(date) };
        !time.is_nan()
    })
}

/// The pattern and the flags of `/a/g`.
fn regular_expression(text: &str) -> Option<(&str, &str)> {
    let (pattern, flags) = text.strip_prefix('/')?.rsplit_once('/')?;
    flags.chars().all(|flag| matches!(flag, 'g' | 'i' | 'm' | 'y')).then_some((pattern, flags))
}

fn unquote(text: &str) -> Cow<'_, str> {
    let inner = ['"', '\'']
        .into_iter()
        .find_map(|quote| text.strip_prefix(quote).and_then(|text| text.strip_suffix(quote)));
    let Some(inner) = inner else { return Cow::Borrowed(text) };
    if !inner.contains('\\') {
        return Cow::Borrowed(inner);
    }
    let mut units: Vec<u16> = vec![];
    let mut rest = inner;
    while let Some(at) = rest.find('\\') {
        units.extend(rest[..at].encode_utf16());
        rest = &rest[at + 1..];
        let mut chars = rest.chars();
        match chars.next() {
            Some('u') => {
                let hex = rest.get(1..5).filter(|hex| hex.chars().all(|it| it.is_ascii_hexdigit()));
                if let Some(unit) = hex.and_then(|hex| u16::from_str_radix(hex, 16).ok()) {
                    units.push(unit);
                    rest = &rest[5..];
                } else {
                    units.push(u16::from(b'\\'));
                }
            }
            Some(char) => {
                let char = match char {
                    'b' => '\u{8}',
                    'f' => '\u{c}',
                    'n' => '\n',
                    'r' => '\r',
                    't' => '\t',
                    char => char,
                };
                units.extend(char.encode_utf16(&mut [0; 2]).iter());
                rest = chars.as_str();
            }
            None => units.push(u16::from(b'\\')),
        }
    }
    units.extend(rest.encode_utf16());
    Cow::Owned(from_units(units))
}

#[test]
fn test() {
    crate::eslint_parity::port_cases::test("config_comment");
}
