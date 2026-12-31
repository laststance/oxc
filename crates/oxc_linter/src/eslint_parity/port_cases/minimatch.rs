//! Describes what `utils/minimatch.rs` says about a pattern and paths.

use std::fmt::Write as _;

use serde_json::Value;

use crate::eslint_parity::{
    source_code::is_whitespace,
    utils::minimatch::{GlobOptions, Minimatch, brace_expand},
};

/// @param `input` - `{"version": 3 | 11, "pattern", "options", "paths": [path]}`.
pub(super) fn describe(input: &Value) -> String {
    let pattern = input["pattern"].as_str().expect("the input has a pattern");
    let is_version_3 = input["version"] == 3;
    let flag = |name: &str| input["options"][name] == true;
    let options = GlobOptions {
        dot: flag("dot"),
        nocomment: flag("nocomment"),
        nonegate: flag("nonegate"),
        match_base: flag("matchBase"),
        nocase: flag("nocase"),
    };
    let matcher = if is_version_3 {
        Minimatch::version_3(pattern, options)
    } else {
        Minimatch::version_11(pattern, options)
    };
    let paths: Vec<&str> = input["paths"]
        .as_array()
        .expect("the input has paths")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let bits = |matches: &dyn Fn(&str) -> bool| -> String {
        paths.iter().map(|path| if matches(path) { '1' } else { '0' }).collect()
    };
    let mut log = format!("negate {}\n", matcher.negate);
    if !is_version_3 {
        let braces = serde_json::to_string(&brace_expand(pattern)).expect("texts are valid JSON");
        let _ = writeln!(log, "braces {braces}");
    }
    // A comment and an empty pattern have no `globSet`
    let read = if is_version_3 { pattern.trim_matches(is_whitespace) } else { pattern };
    if !read.is_empty() && (options.nocomment || !read.starts_with('#')) {
        let globs = serde_json::to_string(&matcher.glob_set).expect("texts are valid JSON");
        let _ = writeln!(log, "globs {globs}");
    }
    let _ = writeln!(log, "match {}", bits(&|path| matcher.matches(path)));
    if is_version_3 {
        let found = matcher
            .make_re()
            .map_or_else(|| "-".to_string(), |regex| bits(&|path| regex.is_match(path)));
        let _ = writeln!(log, "regex {found}");
    }
    log
}
