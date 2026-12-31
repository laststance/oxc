//! Describes how `utils/config_comment.rs` reads a comment.

use serde_json::{Value, json};

use crate::eslint_parity::{
    case::halves_to_json, read_numbers_like_javascript, utils::config_comment::parse_config_comment,
};

/// @param `input` - `{"comment"}`, the text between `/*` and `*/`.
///
/// # Returns
/// The rules as JSON, the text of the error, or `null` for a comment that configures nothing.
pub(super) fn describe(input: &Value) -> String {
    let comment = input["comment"].as_str().expect("the input has a comment");
    let mut answer = match parse_config_comment(comment) {
        None => Value::Null,
        Some(Ok(rules)) => json!({ "rules": rules }),
        Some(Err(error)) => json!({ "error": error }),
    };
    read_numbers_like_javascript(&mut answer);
    format!("{}\n", halves_to_json(&answer.to_string()))
}
