//! Describes the order that `utils/collation` gives names.

use std::cmp::Ordering;

use serde_json::Value;

use crate::eslint_parity::utils::collation::{compare_base_numeric, locale_compare};

/// @param `input` - `{"locale", "isBaseNumeric", "pairs": [[name, name]]}`.
pub(super) fn describe(input: &Value) -> String {
    let locale = input["locale"].as_str().unwrap_or("en");
    let compare = |one: &str, other: &str| {
        if input["isBaseNumeric"] == true {
            compare_base_numeric(one, other)
        } else {
            locale_compare(one, other, locale)
        }
    };
    let text = |value: &Value| value.as_str().expect("a name is text").to_string();
    let signs: Vec<&str> = input["pairs"]
        .as_array()
        .expect("the input has pairs")
        .iter()
        .map(|pair| match compare(&text(&pair[0]), &text(&pair[1])) {
            Ordering::Less => "-1",
            Ordering::Equal => "0",
            Ordering::Greater => "1",
        })
        .collect();
    format!("{}\n", signs.join(" "))
}
