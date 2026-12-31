//! Describes what `utils/is_glob.rs` says about a text.

use serde_json::Value;

use crate::eslint_parity::utils::is_glob::is_glob;

/// @param `input` - `{"text"}`
pub(super) fn describe(input: &Value) -> String {
    format!("{}\n", is_glob(input["text"].as_str().expect("the input has a text")))
}
