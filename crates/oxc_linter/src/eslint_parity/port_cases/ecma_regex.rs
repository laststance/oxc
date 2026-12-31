//! Describes what `utils/ecma_regex.rs` matches.

use std::{cell::Cell, fmt::Write as _};

use serde_json::Value;

use crate::eslint_parity::utils::ecma_regex::{EcmaRegex, escape_pattern, regex_source};

/// @param `input` - `{"pattern", "flags", "texts": [text]}`.
pub(super) fn describe(input: &Value) -> String {
    let pattern = input["pattern"].as_str().expect("the input has a pattern");
    let flags = input["flags"].as_str().unwrap_or("");
    let texts: Vec<&str> = input["texts"]
        .as_array()
        .expect("the input has texts")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let Ok(regex) = EcmaRegex::new(pattern, flags) else { return "error\n".to_string() };
    let mut log = String::new();
    for text in &texts {
        match regex.find(text) {
            None => log.push_str("0\n"),
            // A byte index cannot name the middle of an emoji
            Some(_) if text.chars().any(|char| char.len_utf16() == 2) => log.push_str("1\n"),
            Some(found) => {
                let units = |index: usize| text[..index].encode_utf16().count();
                let _ = writeln!(log, "1 {}-{}", units(found.start), units(found.end));
            }
        }
    }
    // One object remembers where it was with the flags `g` and `y`
    let last_index = Cell::new(0);
    let tested: String =
        texts.iter().map(|text| if regex.test(text, &last_index) { '1' } else { '0' }).collect();
    let _ = writeln!(log, "test {tested}");
    let _ = writeln!(log, "source {}", Value::String(regex_source(pattern)));
    let _ = writeln!(log, "escaped {}", Value::String(escape_pattern(pattern)));
    log
}
