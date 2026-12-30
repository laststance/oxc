//! Regular expressions from rule options, with the meaning they have in JavaScript.
//!
//! The `regex` crate has no lookahead and no back references, and its `\w` and `\d` match more than
//! ASCII. A config that ESLint accepts could fail or match other names there.

use std::fmt;

/// A compiled pattern. It works like `new RegExp(pattern, flags).test(text)` without the `g` flag.
#[derive(Clone)]
pub struct EcmaRegex(regress::Regex, String);

impl EcmaRegex {
    /// # Errors
    /// Returns the reason if JavaScript would throw a `SyntaxError` for this pattern.
    pub fn new(pattern: &str, flags: &str) -> Result<Self, String> {
        regress::Regex::with_flags(pattern, flags)
            .map(|regex| Self(regex, format!("/{pattern}/{flags}")))
            .map_err(|error| format!("Invalid regular expression: /{pattern}/{flags}: {error}"))
    }

    pub fn is_match(&self, text: &str) -> bool {
        self.0.find(text).is_some()
    }
}

impl fmt::Debug for EcmaRegex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.1)
    }
}
