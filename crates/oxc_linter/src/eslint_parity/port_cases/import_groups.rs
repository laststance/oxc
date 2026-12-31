//! Describes the groups that `utils/import_groups.rs` finds in a graph.

use serde_json::Value;

use crate::eslint_parity::utils::import_groups::strong_components;

/// @param `input` - `{"targets"}`, one list per file with the places of the files that it imports
pub(super) fn describe(input: &Value) -> String {
    let targets: Vec<Vec<usize>> =
        serde_json::from_value(input["targets"].clone()).expect("the input has targets");
    let groups = strong_components(&targets);
    format!("{}\n", groups.iter().map(ToString::to_string).collect::<Vec<_>>().join(" "))
}
