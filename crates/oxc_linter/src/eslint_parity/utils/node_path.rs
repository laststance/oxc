//! The functions of `path.posix` in Node.js, for rules that compare or build paths as text.
//!
//! `std::path` keeps `..` and has no relative path, so its results would differ in messages.

use std::{
    fs,
    path::{Component, Path, PathBuf},
    sync::LazyLock,
};

/// Whether names that differ only in casing lead to different files.
pub static HAS_CASE_SENSITIVE_FILES: LazyLock<bool> = LazyLock::new(|| {
    let program = std::env::current_exe().unwrap_or_default().to_string_lossy().into_owned();
    let changed: String = program
        .chars()
        .map(|char| {
            if char.is_ascii_lowercase() {
                char.to_ascii_uppercase()
            } else {
                char.to_ascii_lowercase()
            }
        })
        .collect();
    changed == program || !fs::exists(changed).unwrap_or(false)
});

/// Joins the parts of a path and resolves `.` and `..` in it.
fn normalize_parts(path: &str, allows_above_root: bool) -> String {
    let mut parts: Vec<&str> = vec![];
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.last().is_some_and(|last| *last != "..") {
                    parts.pop();
                } else if allows_above_root {
                    parts.push("..");
                }
            }
            part => parts.push(part),
        }
    }
    parts.join("/")
}

pub fn is_absolute(path: &str) -> bool {
    path.starts_with('/')
}

/// `path.normalize`
pub fn normalize(path: &str) -> String {
    if path.is_empty() {
        return ".".to_string();
    }
    let is_absolute = is_absolute(path);
    let mut result = normalize_parts(path, !is_absolute);
    if result.is_empty() {
        if is_absolute {
            return "/".to_string();
        }
        return if path.ends_with('/') { "./".to_string() } else { ".".to_string() };
    }
    if path.ends_with('/') {
        result.push('/');
    }
    if is_absolute { format!("/{result}") } else { result }
}

/// `path.join` of two parts.
pub fn join(base: &str, path: &str) -> String {
    match (base.is_empty(), path.is_empty()) {
        (true, true) => ".".to_string(),
        (true, false) => normalize(path),
        (false, true) => normalize(base),
        (false, false) => normalize(&format!("{base}/{path}")),
    }
}

/// `path.resolve(base, path)`, where `base` is absolute.
pub fn resolve(base: &str, path: &str) -> String {
    let full = if is_absolute(path) {
        normalize_parts(path, false)
    } else {
        normalize_parts(&format!("{base}/{path}"), false)
    };
    format!("/{full}")
}

/// [`resolve`] for a path of the file system, which has other separators on Windows.
pub fn resolve_path(base: &Path, path: &Path) -> PathBuf {
    let mut result = PathBuf::new();
    for component in base.join(path).components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                result.pop();
            }
            component => result.push(component),
        }
    }
    result
}

/// `path.dirname`
pub fn dirname(path: &str) -> &str {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return if path.is_empty() { "." } else { "/" };
    }
    match trimmed.rfind('/') {
        None => ".",
        Some(at) => {
            let parent = trimmed[..at].trim_end_matches('/');
            if parent.is_empty() { "/" } else { parent }
        }
    }
}

/// `path.basename`
pub fn basename(path: &str) -> &str {
    let path = path.trim_end_matches('/');
    path.rfind('/').map_or(path, |at| &path[at + 1..])
}

/// `path.extname`, with the dot. A name such as `.eslintrc` has none.
pub fn extname(path: &str) -> &str {
    let name = basename(path);
    match name.rfind('.') {
        None | Some(0) => "",
        // `..` is a folder, not a name with an extension
        Some(_) if name == ".." => "",
        Some(at) => &name[at..],
    }
}

/// `path.relative(from, to)`, where both are absolute.
pub fn relative(from: &str, to: &str) -> String {
    let (from, to) = (normalize_parts(from, false), normalize_parts(to, false));
    let parts = |path: &str| -> Vec<String> {
        path.split('/').filter(|part| !part.is_empty()).map(ToString::to_string).collect()
    };
    let (from, to) = (parts(&from), parts(&to));
    let shared = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let up = from[shared..].iter().map(|_| "..".to_string());
    up.chain(to[shared..].iter().cloned()).collect::<Vec<_>>().join("/")
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn paths_match_what_node_gives() {
        assert_eq!(normalize("./a//b/../c/"), "a/c/");
        assert_eq!(normalize("../../a/.."), "../..");
        assert_eq!(normalize("./"), "./");
        assert_eq!(normalize("/.."), "/");
        assert_eq!(join("a/b", "../c"), "a/c");
        assert_eq!(resolve("/a/b", "../c/./d/"), "/a/c/d");
        assert_eq!(resolve("/a/b", "/c/../d"), "/d");
        assert_eq!(dirname("/a/b/"), "/a");
        assert_eq!(dirname("/a"), "/");
        assert_eq!(dirname("a"), ".");
        assert_eq!(basename("/a/b.js/"), "b.js");
        assert_eq!(extname("a/b.d.ts"), ".ts");
        assert_eq!(extname(".eslintrc"), "");
        assert_eq!(extname("a."), ".");
        assert_eq!(relative("/a/b/c", "/a/d"), "../../d");
        assert_eq!(relative("/a", "/a"), "");
        assert_eq!(relative("/", "/a"), "a");
    }
}
