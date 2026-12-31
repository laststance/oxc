//! Describes which paths `utils/node_ignore.rs` ignores.

use serde_json::Value;

use crate::eslint_parity::utils::node_ignore::NodeIgnore;

/// @param `input` - `{"patterns": [line], "ignoreCase", "paths": [path]}`.
pub(super) fn describe(input: &Value) -> String {
    let texts = |name: &str| -> Vec<String> {
        input[name]
            .as_array()
            .expect("the input has a list")
            .iter()
            .filter_map(Value::as_str)
            .map(String::from)
            .collect()
    };
    let ignore_case = input["ignoreCase"] != false;
    let Ok(matcher) = NodeIgnore::with_case(&texts("patterns"), ignore_case) else {
        return "error\n".to_string();
    };
    let mut log: String =
        texts("paths").iter().map(|path| if matcher.ignores(path) { '1' } else { '0' }).collect();
    log.push('\n');
    log
}
