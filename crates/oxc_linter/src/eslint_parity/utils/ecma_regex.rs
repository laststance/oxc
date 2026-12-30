//! Regular expressions from rule options, with the meaning they have in JavaScript.
//!
//! The `regex` crate has no lookahead and no back references, and its `\w` and `\d` match more than
//! ASCII. A config that ESLint accepts could fail or match other names there.

use std::{fmt, ops::Range};

use serde::Deserialize;

/// A compiled pattern. It works like `new RegExp(pattern, flags).test(text)` without the `g` flag.
#[derive(Clone)]
pub struct EcmaRegex {
    regex: regress::Regex,
    is_unicode: bool,
    source: String,
}

impl EcmaRegex {
    /// # Errors
    /// Returns the reason if JavaScript would throw a `SyntaxError` for this pattern.
    pub fn new(pattern: &str, flags: &str) -> Result<Self, String> {
        let source = format!("/{pattern}/{flags}");
        let regex = regress::Regex::with_flags(pattern, flags)
            .map_err(|error| format!("Invalid regular expression: {source}: {error}"))?;
        Ok(Self { regex, is_unicode: flags.contains(['u', 'v']), source })
    }

    pub fn is_match(&self, text: &str) -> bool {
        // Without the `u` flag, an emoji is two characters
        if !self.is_unicode && text.chars().any(|char| char.len_utf16() == 2) {
            let units: Vec<u16> = text.encode_utf16().collect();
            return self.regex.find_from_ucs2(&units, 0).next().is_some();
        }
        self.regex.find(text).is_some()
    }

    /// Byte range of the first match, for originals that cut it out with `text.replace(regex, "")`.
    pub fn find(&self, text: &str) -> Option<Range<usize>> {
        self.regex.find(text).map(|found| found.range())
    }
}

impl fmt::Debug for EcmaRegex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.source)
    }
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
