//! Describes what `utils/js_date.rs` reads from a text, from parts and from a number.

use serde_json::Value as Json;

use oxc_syntax::number::ToJsString;

use crate::eslint_parity::utils::{
    js_date::{date_from_parts, date_text, parse_date, time_clip},
    static_value::Value,
};

/// @param `input` - `{"text"}`, `{"parts": [number]}` or `{"time": number}`, with each number as text.
pub(super) fn describe(input: &Json) -> String {
    let number = |value: &Json| -> f64 {
        value.as_str().and_then(|text| text.parse().ok()).expect("a number is a text")
    };
    if let Some(text) = input["text"].as_str() {
        return format!("{}\n", number_text(parse_date(text)));
    }
    if let Some(parts) = input["parts"].as_array() {
        let parts: Vec<Value> = parts.iter().map(|part| Value::Number(number(part))).collect();
        let time = date_from_parts(&parts).unwrap_or_else(|_| panic!("a number does not throw"));
        return format!("{}\n", number_text(time));
    }
    let time = time_clip(number(&input["time"]));
    format!("{} {}\n", number_text(time), date_text(time))
}

/// `String(number)`, but with the sign of a zero.
pub(super) fn number_text(number: f64) -> String {
    if number == 0.0 && number.is_sign_negative() {
        "-0".to_string()
    } else {
        number.to_js_string()
    }
}
