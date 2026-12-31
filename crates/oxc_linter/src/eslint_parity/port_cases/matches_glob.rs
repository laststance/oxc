//! Describes which paths `utils/matches_glob.rs` matches with a pattern.

use serde_json::Value;

use crate::eslint_parity::utils::matches_glob::matches_glob;

/// @param `input` - `{"pattern", "paths": [path]}`.
pub(super) fn describe(input: &Value) -> String {
    let pattern = input["pattern"].as_str().expect("the input has a pattern");
    let paths = input["paths"].as_array().expect("the input has paths");
    let bits: String = paths
        .iter()
        .filter_map(Value::as_str)
        .map(|path| if matches_glob(path, pattern) { '1' } else { '0' })
        .collect();
    format!("{bits}\n")
}
