//! Describes the options that `utils/prettier_config.rs` finds for a file, and whether it ignores it.

use std::{
    fs, process,
    sync::atomic::{AtomicUsize, Ordering},
};

use serde_json::Value;

use crate::eslint_parity::utils::prettier_config::PrettierConfigs;

/// @param `input` - `{"files", "file", "settings"}`. `files` has the content of each file of a project
/// by its path, and `settings` is the second argument of `getFileInfo`.
pub(super) fn describe(input: &Value) -> String {
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    let number = COUNT.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!("prettier-config-{}-{number}", process::id()));
    fs::create_dir_all(root.join(".git")).unwrap();
    let root = root.canonicalize().unwrap();
    for (name, content) in input["files"].as_object().expect("the input has files") {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content.as_str().unwrap()).unwrap();
    }
    let configs = PrettierConfigs::default();
    let file = root.join(input["file"].as_str().expect("the input names a file"));
    let settings = input["settings"].as_object().expect("the input has settings");
    // A panic of a mutant would leave the folder behind
    let answer = std::panic::catch_unwind(|| {
        let options = configs.resolve(&file).map(|it| in_order(&Value::Object(it)));
        let options = options.unwrap_or_else(|_| "broken".to_string());
        let is_ignored = configs.is_ignored(&file, &root, settings).unwrap();
        format!("{options}\n{}\n", if is_ignored { "ignored" } else { "not ignored" })
    });
    fs::remove_dir_all(root).unwrap();
    answer.unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

/// JSON with sorted keys, where a number is written as in JavaScript.
fn in_order(value: &Value) -> String {
    match value {
        Value::Object(entries) => {
            let mut entries: Vec<_> = entries
                .iter()
                .map(|(key, value)| (key, format!("{}:{}", Value::from(&**key), in_order(value))))
                .collect();
            entries.sort_by_key(|(key, _)| key.encode_utf16().collect::<Vec<_>>());
            let entries: Vec<_> = entries.into_iter().map(|(_, text)| text).collect();
            format!("{{{}}}", entries.join(","))
        }
        Value::Array(items) => {
            format!("[{}]", items.iter().map(in_order).collect::<Vec<_>>().join(","))
        }
        // `prettier_config.rs` has it for the `Infinity` of the original
        Value::Number(number) if number.as_u64() == Some(u32::MAX.into()) => "Infinity".to_string(),
        Value::Number(number) => number.as_f64().unwrap().to_string(),
        value => value.to_string(),
    }
}
