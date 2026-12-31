//! Describes the static value that `utils/static_value.rs` finds.

use serde_json::Value;

use oxc_ast::AstKind;

use super::with_context;
use crate::eslint_parity::utils::static_value::static_value;

/// @param `input` - `{"code"}`, a TypeScript program with a call of `use`.
///
/// @returns The text of the value of the first argument of `use`, or `none` without a static value.
pub(super) fn describe(input: &Value) -> String {
    let code = input["code"].as_str().expect("the input has code");
    let found = with_context(code, "ts", &Value::Null, |ctx| {
        let argument = ctx.nodes().iter().find_map(|node| match node.kind() {
            AstKind::CallExpression(call) if call.callee.is_specific_id("use") => {
                call.arguments.first()?.as_expression()
            }
            _ => None,
        });
        static_value(argument.expect("the program calls `use`"), ctx)
            .map_or_else(|| "none".to_string(), |value| value.describe())
    });
    found.unwrap_or_else(|| "parse error".to_string())
}
