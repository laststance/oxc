//! Describes the error that `utils/json_error.rs` finds in a text.

use serde_json::Value;

use crate::eslint_parity::utils::json_error::describe_json_error;

/// @param `input` - `{"text"}`.
pub(super) fn describe(input: &Value) -> String {
    let text = input["text"].as_str().expect("the input has a text");
    format!("{}\n", describe_json_error(text).unwrap_or_else(|| "valid".to_string()))
}
