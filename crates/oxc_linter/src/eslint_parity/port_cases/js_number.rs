//! Describes what `utils/js_number.rs` reads from a text, writes for a number and says about a literal.

use serde_json::Value as Json;

use oxc_ast::AstKind;

use super::{js_date::number_text, with_context};
use crate::eslint_parity::utils::{
    js_number::{format_number, loses_precision, parse_float, parse_int},
    static_value::{Stop, Value},
};

/// @param `input` - `{"text", "radix"}`, `{"number", "method", "argument"}` or `{"literal"}`, where
/// `number` and `argument` are texts.
pub(super) fn describe(input: &Json) -> String {
    if let Some(literal) = input["literal"].as_str() {
        return describe_literal(literal);
    }
    if let Some(text) = input["text"].as_str() {
        let radix = input["radix"].as_i64().and_then(|radix| i32::try_from(radix).ok());
        let whole = parse_int(text, radix.unwrap_or(0));
        return format!("{} {}\n", number_text(whole), number_text(parse_float(text)));
    }
    let number = |name: &str| input[name].as_str().and_then(|text| text.parse::<f64>().ok());
    let method = input["method"].as_str().expect("the input has a method");
    let argument = number("argument").map_or(Value::Undefined, Value::Number);
    match format_number(method, number("number").expect("the input has a number"), &argument) {
        Ok(text) => format!("{text}\n"),
        Err(Stop::Throws) => "throws\n".to_string(),
        Err(_) => "unknown\n".to_string(),
    }
}

fn describe_literal(literal: &str) -> String {
    let found = with_context(literal, "script", &Json::Null, |ctx| {
        ctx.nodes().iter().find_map(|node| match node.kind() {
            AstKind::NumericLiteral(literal) => {
                Some(loses_precision(ctx.source_range(literal.span), literal.value))
            }
            _ => None,
        })
    });
    found.map_or_else(
        || "parse error".to_string(),
        |loses| format!("{}\n", loses.expect("the program is a number")),
    )
}
