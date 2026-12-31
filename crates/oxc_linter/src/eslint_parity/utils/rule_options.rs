//! Options that several rules read the same way.

use schemars::JsonSchema;
use serde::Deserialize;

use super::ecma_regex::EcmaRegex;

/// An option that is either a number or an object, as the `max-*` rules and `complexity` take.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum NumberOr<T> {
    Number(u64),
    Object(T),
}

impl<T: Default> Default for NumberOr<T> {
    fn default() -> Self {
        Self::Object(T::default())
    }
}

/// The limit that `max` or the older `maximum` of an options object mean.
///
/// The originals read `option.maximum || option.max`, so `{ "maximum": 0 }` alone gives no limit
/// and nothing is reported.
pub fn limit_of(maximum: Option<u64>, max: Option<u64>, default: u64) -> Option<u64> {
    if maximum.is_none() && max.is_none() {
        return Some(default);
    }
    maximum.filter(|maximum| *maximum > 0).or(max)
}

/// Reads a list of patterns with the `u` flag, for `#[serde(deserialize_with)]`.
pub fn deserialize_patterns<'de, D>(deserializer: D) -> Result<Vec<EcmaRegex>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Vec::<String>::deserialize(deserializer)?
        .iter()
        .map(|pattern| EcmaRegex::new(pattern, "u").map_err(serde::de::Error::custom))
        .collect()
}

/// A regular expression of an option, with the text it has in a message.
#[derive(Debug, Clone)]
pub struct NamePattern {
    pub regex: EcmaRegex,
    pub text: String,
}

impl NamePattern {
    /// An empty pattern counts as missing, as the original tests for a truthy value.
    pub fn new(pattern: Option<&String>) -> Result<Option<Self>, String> {
        let Some(pattern) = pattern.filter(|pattern| !pattern.is_empty()) else { return Ok(None) };
        Ok(Some(Self { regex: EcmaRegex::new(pattern, "u")?, text: regex_text(pattern) }))
    }
}

/// `String(new RegExp(pattern, "u"))`, which escapes a slash outside of a class.
fn regex_text(pattern: &str) -> String {
    let mut text = String::from("/");
    let (mut escaped, mut in_class) = (false, false);
    for char in pattern.chars() {
        match char {
            '\n' => text.push_str(if escaped { "n" } else { "\\n" }),
            '\r' => text.push_str(if escaped { "r" } else { "\\r" }),
            '/' if !escaped && !in_class => text.push_str("\\/"),
            char => text.push(char),
        }
        if !escaped {
            in_class = (in_class || char == '[') && char != ']';
        }
        escaped = !escaped && char == '\\';
    }
    text.push_str("/u");
    text
}
