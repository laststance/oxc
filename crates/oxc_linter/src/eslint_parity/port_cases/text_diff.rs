//! Describes the differences that `utils/text_diff.rs` finds between two texts.

use std::fmt::Write as _;

use serde_json::Value;

use crate::eslint_parity::utils::text_diff::{generate_differences, show_invisibles};

/// @param `input` - `{"source", "formatted"}`
pub(super) fn describe(input: &Value) -> String {
    let text = |name: &str| input[name].as_str().expect("the input has both texts");
    let mut log = String::new();
    for it in generate_differences(text("source"), text("formatted")) {
        let _ = writeln!(
            log,
            "{}+{} {} to {} shown as {} to {}",
            it.offset,
            it.delete_len,
            Value::from(it.delete_text.as_str()),
            Value::from(it.insert_text.as_str()),
            show_invisibles(&it.delete_text),
            show_invisibles(&it.insert_text),
        );
    }
    log
}
