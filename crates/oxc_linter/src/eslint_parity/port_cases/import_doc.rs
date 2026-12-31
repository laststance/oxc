//! Describes what `utils/import_doc.rs` reads from a doc comment.

use std::fmt::Write as _;

use serde_json::Value;

use crate::eslint_parity::utils::{
    import::Original,
    import_doc::{tags_of, tomdoc_tag},
};

/// @param `input` - `{"comment", "plugin"}`, or `{"comments"}` for the TomDoc style.
pub(super) fn describe(input: &Value) -> String {
    if let Some(comments) = input["comments"].as_array() {
        return match tomdoc_tag(comments.iter().filter_map(Value::as_str)) {
            Some(tag) => format!("{} {}\n", tag.title, Value::String(tag.description)),
            None => "none\n".to_string(),
        };
    }
    let original = match input["plugin"].as_str() {
        Some("import") => Original::Import,
        _ => Original::ImportX,
    };
    let mut log = String::new();
    for tag in tags_of(input["comment"].as_str().expect("the input has a comment"), original) {
        let _ = match tag.title.as_str() {
            "deprecated" => writeln!(log, "deprecated {}", Value::String(tag.description)),
            // Only `eslint-plugin-import-x` looks for types in comments
            title @ ("typedef" | "callback") if original == Original::ImportX => {
                writeln!(log, "{title} {}", Value::String(tag.name))
            }
            "module" => writeln!(log, "module"),
            _ => Ok(()),
        };
    }
    log
}
