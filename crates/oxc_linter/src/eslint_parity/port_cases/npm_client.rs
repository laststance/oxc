//! Describes the command that `utils/npm_client.rs` gives.

use serde_json::Value;

use crate::eslint_parity::utils::npm_client::install_command;

/// @param `input` - `{"agent", "name"}`
pub(super) fn describe(input: &Value) -> String {
    let text = |field: &str| input[field].as_str().expect("the input has both texts");
    format!("{}\n", install_command(text("agent"), text("name")))
}
