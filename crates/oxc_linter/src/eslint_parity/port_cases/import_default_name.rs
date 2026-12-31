//! Describes which name `utils/import_default_name.rs` finds.

use serde_json::Value;

use crate::eslint_parity::utils::import_default_name::find;

/// @param `input` - `{"expression"}`, what stands behind `export default `.
pub(super) fn describe(input: &Value) -> String {
    let expression = input["expression"].as_str().expect("the input has an expression");
    let name = find(&format!("export default {expression}"));
    format!("{}\n", name.as_deref().unwrap_or("no name"))
}
