//! Describes what `utils/regexpp.rs` reads from a pattern.

use std::fmt::Write as _;

use serde_json::Value;

use crate::eslint_parity::utils::{
    js_text::{half_of, units},
    regexpp::{Character, ClassElement, LATEST_ECMA_VERSION, Mode, parse_pattern},
};

fn character(character: Character) -> String {
    format!("{}-{}:{:x}", character.start, character.end, character.value)
}

/// @param `input` - `{"pattern", "flags", "ecmaVersion"}`, the last two optional.
pub(super) fn describe(input: &Value) -> String {
    let pattern = units(input["pattern"].as_str().expect("the input has a pattern"));
    let mode = Mode::of(input["flags"].as_str().unwrap_or_default());
    let ecma_version = input["ecmaVersion"].as_u64().unwrap_or(LATEST_ECMA_VERSION);
    let parsed = match parse_pattern(&pattern, mode, ecma_version) {
        Ok(parsed) => parsed,
        // A message can quote half an emoji, which the text of this module stands in for
        Err(message) => {
            return message
                .chars()
                .map(|c| if half_of(c).is_some() { '\u{fffd}' } else { c })
                .collect();
        }
    };
    let mut log = String::from("ok\n");
    for class in &parsed.classes {
        let _ = write!(log, "class {}-{}", class.start, class.end);
        for element in &class.elements {
            let _ = match element {
                ClassElement::Character(one) => write!(log, " {}", character(*one)),
                ClassElement::Range(min, max) => {
                    write!(log, " [{} {}]", character(*min), character(*max))
                }
                ClassElement::Other => write!(log, " other"),
            };
        }
        log.push('\n');
    }
    log
}
