//! Describes how `utils/natural_compare.rs` orders names.

use serde_json::Value;

use crate::eslint_parity::utils::natural_compare::natural_compare;

/// @param `input` - `{"pairs": [[name, name]]}`.
pub(super) fn describe(input: &Value) -> String {
    let units = |value: &Value| -> Vec<u16> {
        value.as_str().expect("a name is text").encode_utf16().collect()
    };
    let signs: Vec<&str> = input["pairs"]
        .as_array()
        .expect("the input has pairs")
        .iter()
        .map(|pair| match natural_compare(&units(&pair[0]), &units(&pair[1])) {
            std::cmp::Ordering::Less => "-1",
            std::cmp::Ordering::Equal => "0",
            std::cmp::Ordering::Greater => "1",
        })
        .collect();
    format!("{}\n", signs.join(" "))
}
