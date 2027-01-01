//! Describes the values that `utils/js_text.rs` gives strings and JSX text.

use std::fmt::Write as _;

use serde_json::Value;

use oxc_ast::AstKind;
use oxc_type_aware::core::stringutil::encode_js_string_rune;

use super::with_context;
use crate::{
    context::LintContext,
    eslint_parity::utils::js_text::{
        compare_text, contains_ignoring_case, from_typescript, from_units, half_of,
        is_lower_case_of, js_trim, jsx_child_text, literal_value, units, without_halves,
    },
};

/// @param `input` - `{"code", "type": "jsx" | "tsx"}`, or two lists of UTF-16 units as `texts`.
pub(super) fn describe(input: &Value) -> String {
    if let Some(texts) = input["texts"].as_array() {
        let [one, other] = [0, 1].map(|at| {
            let units: Vec<u16> =
                serde_json::from_value(texts[at].clone()).expect("a text is a list of units");
            from_units(units)
        });
        return compare(&one, &other);
    }
    let code = input["code"].as_str().expect("the input has code");
    let kind = input["type"].as_str().unwrap_or("jsx");
    with_context(code, kind, &Value::Null, describe_strings)
        .unwrap_or_else(|| "parse error".to_string())
}

fn hex(text: &str) -> String {
    units(text).iter().map(|unit| format!("{unit:x}")).collect::<Vec<_>>().join(",")
}

fn compare(one: &str, other: &str) -> String {
    let mut log = format!("order {}\n", compare_text(one, other) as i8);
    let _ = writeln!(log, "lower {}", is_lower_case_of(other, one));
    if one.is_ascii() && other.is_ascii() {
        let _ = writeln!(log, "holds {}", contains_ignoring_case(one, other));
    }
    // The way the checker writes a text
    let typescript: String = one
        .chars()
        .map(|char| encode_js_string_rune(half_of(char).map_or(u32::from(char), u32::from)))
        .collect();
    let _ = writeln!(log, "typescript {}", hex(&from_typescript(&typescript)));
    let _ = writeln!(log, "written {}", hex(&without_halves(one)));
    log
}

fn describe_strings(ctx: &LintContext) -> String {
    let mut found: Vec<(u32, &str, String)> = ctx
        .nodes()
        .iter()
        .filter_map(|node| match node.kind() {
            AstKind::StringLiteral(literal) => {
                let value = literal_value(literal, ctx.semantic());
                Some((literal.span.start, "string", value.into_owned()))
            }
            AstKind::JSXText(text) => {
                let value = jsx_child_text(text, ctx.semantic());
                Some((text.span.start, "text", value.into_owned()))
            }
            _ => None,
        })
        .collect();
    found.sort_by_key(|(start, ..)| *start);
    let mut log = String::new();
    for (_, kind, value) in found {
        let _ = writeln!(log, "{kind} {} trimmed {}", hex(&value), hex(js_trim(&value)));
    }
    log
}
