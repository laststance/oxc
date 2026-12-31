//! The options of `tsconfig.json` that decide whether a module has a default export.

use std::{fs, path::Path};

use cow_utils::CowUtils;
use serde_json::{Map, Value};

use super::{import::Original, node_path};

/// What the import rules want to know about the TypeScript project.
#[derive(Debug, Default, Clone, Copy)]
pub struct TsconfigOptions {
    /// `esModuleInterop`
    pub has_interop: bool,
    /// `allowSyntheticDefaultImports`. `has_interop` implies it, which this does not say.
    pub allows_synthetic_default: bool,
}

/// Reads the closest `tsconfig.json` in or above a folder.
pub fn read(folder: &str, original: Original) -> TsconfigOptions {
    let mut current = folder;
    let path = loop {
        let path = node_path::join(current, "tsconfig.json");
        if fs::exists(&path).unwrap_or(false) {
            break path;
        }
        if current == "/" {
            return TsconfigOptions::default();
        }
        current = node_path::dirname(current);
    };
    let options = compiler_options(&path, &mut vec![]);
    let get = |name: &str| options.get(name).and_then(Value::as_bool);
    if original == Original::Import {
        // It asks TypeScript, which only gives what the file says
        return TsconfigOptions {
            has_interop: get("esModuleInterop").unwrap_or(false),
            allows_synthetic_default: false,
        };
    }
    // `get-tsconfig` fills in what other options imply
    let text = |name: &str| {
        let value = options.get(name).and_then(Value::as_str).unwrap_or_default();
        value.cow_to_ascii_lowercase().into_owned()
    };
    let module = text("module");
    let is_node =
        matches!(module.as_str(), "node16" | "node18" | "node20" | "nodenext" | "preserve");
    let has_interop = get("esModuleInterop").unwrap_or(is_node);
    let resolution = text("moduleResolution");
    let is_bundler = resolution == "bundler" || (resolution.is_empty() && module == "preserve");
    TsconfigOptions {
        has_interop,
        allows_synthetic_default: get("allowSyntheticDefaultImports")
            .unwrap_or(is_node || is_bundler || module == "system"),
    }
}

/// Reads `compilerOptions` of a file and of those it extends.
///
/// @param `seen` - Files on the way here, so that a circle ends.
fn compiler_options(path: &str, seen: &mut Vec<String>) -> Map<String, Value> {
    if seen.iter().any(|other| other == path) {
        return Map::new();
    }
    seen.push(path.to_string());
    let config = read_with_comments(path).unwrap_or_default();
    let extends = match config.get("extends") {
        Some(Value::String(name)) => vec![name.as_str()],
        Some(Value::Array(names)) => names.iter().filter_map(Value::as_str).collect(),
        _ => vec![],
    };
    let mut options = Map::new();
    for name in extends {
        if let Some(base) = find_base(name, node_path::dirname(path)) {
            options.extend(compiler_options(&base, seen));
        }
    }
    if let Some(own) = config.get("compilerOptions").and_then(Value::as_object) {
        options.extend(own.clone());
    }
    options
}

/// Finds the file that `extends` names.
fn find_base(name: &str, folder: &str) -> Option<String> {
    let find = |path: String| {
        let candidates = [path.clone(), format!("{path}.json"), format!("{path}/tsconfig.json")];
        candidates.into_iter().find(|candidate| Path::new(candidate).is_file())
    };
    if name.starts_with('.') || name.starts_with('/') {
        return find(node_path::resolve(folder, name));
    }
    let mut current = folder;
    loop {
        if let Some(found) = find(node_path::join(current, &format!("node_modules/{name}"))) {
            return Some(found);
        }
        if current == "/" {
            return None;
        }
        current = node_path::dirname(current);
    }
}

fn read_with_comments(path: &str) -> Option<Value> {
    let mut text = fs::read_to_string(path).ok()?;
    json_strip_comments::strip(&mut text).ok()?;
    serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
}
