//! Describes which paths `utils/picomatch.rs` matches.

use serde_json::Value;

use crate::eslint_parity::utils::picomatch::Picomatch;

/// @param `input` - `{"glob", "paths"}`
pub(super) fn describe(input: &Value) -> String {
    let Some(glob) = Picomatch::new(input["glob"].as_str().expect("the input has a glob")) else {
        return "broken\n".to_string();
    };
    let matches = |by_name: bool| -> String {
        let paths = input["paths"].as_array().into_iter().flatten().filter_map(Value::as_str);
        paths.map(|path| if glob.is_match(path, by_name) { '1' } else { '0' }).collect()
    };
    format!("path {}\nname {}\n", matches(false), matches(true))
}
