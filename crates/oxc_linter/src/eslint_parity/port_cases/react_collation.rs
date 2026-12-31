//! Describes the order that `utils/react_collation` gives names.

use std::cmp::Ordering;

use serde_json::Value;

use crate::eslint_parity::utils::react_collation::locale_compare;

/// @param `input` - `{"locale", "pairs": [[name, name]]}`.
pub(super) fn describe(input: &Value) -> String {
    let locale = input["locale"].as_str().unwrap_or("en");
    let text = |value: &Value| value.as_str().expect("a name is text").to_string();
    let signs: Vec<&str> = input["pairs"]
        .as_array()
        .expect("the input has pairs")
        .iter()
        .map(|pair| match locale_compare(&text(&pair[0]), &text(&pair[1]), locale) {
            Ordering::Less => "-1",
            Ordering::Equal => "0",
            Ordering::Greater => "1",
        })
        .collect();
    format!("{}\n", signs.join(" "))
}
