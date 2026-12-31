//! Describes the values that `utils/js_text.rs` gives strings and JSX text.

use std::fmt::Write as _;

use serde_json::Value;

use oxc_ast::AstKind;

use super::with_context;
use crate::{
    context::LintContext,
    eslint_parity::utils::js_text::{js_trim, jsx_child_text, literal_value, units},
};

/// @param `input` - `{"code", "type": "jsx" | "tsx"}`.
pub(super) fn describe(input: &Value) -> String {
    let code = input["code"].as_str().expect("the input has code");
    let kind = input["type"].as_str().unwrap_or("jsx");
    with_context(code, kind, &Value::Null, describe_strings)
        .unwrap_or_else(|| "parse error".to_string())
}

fn describe_strings(ctx: &LintContext) -> String {
    let hex = |text: &str| {
        units(text).iter().map(|unit| format!("{unit:x}")).collect::<Vec<_>>().join(",")
    };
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
