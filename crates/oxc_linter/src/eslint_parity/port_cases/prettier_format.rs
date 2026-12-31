//! Describes what `utils/prettier_format.rs` makes of a file.

use std::path::Path;

use serde_json::Value;

use oxc_span::SourceType;

use crate::eslint_parity::utils::prettier_format::{FormatSettings, format};

/// @param `input` - `{"file", "source", "options"}`
pub(super) fn describe(input: &Value) -> String {
    let text = |key: &str| input[key].as_str().expect("the input has a file and a source");
    let source = text("source");
    let source_type = SourceType::from_path(Path::new(text("file"))).expect("a known extension");
    let options = input["options"].as_object().cloned().unwrap_or_default();
    match FormatSettings::new(&options).map(|settings| format(source, source_type, &settings)) {
        Ok(Ok(formatted)) => format!("formatted\n{}", formatted.as_deref().unwrap_or(source)),
        _ => "refused\n".to_string(),
    }
}
