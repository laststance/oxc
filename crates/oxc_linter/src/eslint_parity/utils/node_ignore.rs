//! Port of the npm package `ignore`, which ESLint uses for patterns in the style of `.gitignore`.
//!
//! The `ignore` crate reads the same syntax, but a few patterns differ. For example, `!a/b` cannot
//! bring back a file here once the pattern `a` ignored its folder.

use std::fmt::Write as _;

use cow_utils::CowUtils;
use regress::{Match, Regex};

use crate::eslint_parity::utils::{ecma_regex::EcmaRegex, js_text::js_trim};

#[derive(Debug, Clone, Default)]
pub struct NodeIgnore(Vec<IgnoreRule>);

#[derive(Debug, Clone)]
struct IgnoreRule {
    is_negative: bool,
    regex: EcmaRegex,
}

impl NodeIgnore {
    /// @param `patterns` - Lines of a `.gitignore` file. Empty lines and comments are left out.
    /// # Errors
    /// Returns the reason if a pattern turns into an invalid regular expression.
    pub fn new(patterns: &[String]) -> Result<Self, String> {
        Self::with_case(patterns, true)
    }

    /// [`Self::new`] with the `ignoreCase` option of the original, which is on by default.
    pub fn with_case(patterns: &[String], ignore_case: bool) -> Result<Self, String> {
        let ends_in_backslash = compile(r"(?:[^\\]|^)\\$");
        patterns
            .iter()
            .filter(|pattern| {
                !js_trim(pattern).is_empty()
                    && ends_in_backslash.find(pattern).is_none()
                    && !pattern.starts_with('#')
            })
            .map(|pattern| {
                let (is_negative, pattern) = pattern
                    .strip_prefix('!')
                    .map_or((false, pattern.as_str()), |rest| (true, rest));
                // A backslash keeps `!` and `#` at the start from having a meaning
                let pattern = match pattern.strip_prefix('\\') {
                    Some(rest) if rest.starts_with(['!', '#']) => rest,
                    _ => pattern,
                };
                EcmaRegex::new(&regex_source(pattern), if ignore_case { "i" } else { "" })
                    .map(|regex| IgnoreRule { is_negative, regex })
                    .map_err(|error| format!("Invalid pattern `{pattern}`: {error}"))
            })
            .collect::<Result<_, _>>()
            .map(Self)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether the patterns ignore the path or a folder around it.
    pub fn ignores(&self, path: &str) -> bool {
        path.match_indices('/').any(|(slash, _)| self.test(&path[..=slash])) || self.test(path)
    }

    fn test(&self, path: &str) -> bool {
        self.0.iter().fold(false, |is_ignored, rule| {
            // A rule that would not change the result does not run
            if is_ignored == rule.is_negative && rule.regex.is_match(path) {
                !rule.is_negative
            } else {
                is_ignored
            }
        })
    }
}

fn compile(pattern: &str) -> Regex {
    Regex::new(pattern).unwrap()
}

/// Turns a pattern into a regular expression with the same steps as the original, in its order.
fn regex_source(pattern: &str) -> String {
    let group = |text: &str, found: &Match, index: usize| -> String {
        found.group(index).map_or_else(String::new, |range| text[range].to_string())
    };
    // Only pairs of backslashes stay, a single one escapes what follows
    let pairs = |slashes: &str| slashes[..slashes.len() - slashes.len() % 2].to_string();

    let mut source = pattern.strip_prefix('\u{feff}').unwrap_or(pattern).to_string();
    let mut replace = |regex: &str, is_global: bool, with: &dyn Fn(&str, &Match) -> String| {
        let regex = compile(regex);
        let mut result = String::with_capacity(source.len());
        let mut end = 0;
        for found in regex.find_iter(&source).take(if is_global { usize::MAX } else { 1 }) {
            result.push_str(&source[end..found.start()]);
            result.push_str(&with(&source, &found));
            end = found.end();
        }
        result.push_str(&source[end..]);
        source = result;
    };

    // Spaces at the end only count after a backslash
    replace(r"((?:\\\\)*?)(\\?\s+)$", false, &|text, found| {
        let space = if group(text, found, 2).starts_with('\\') { " " } else { "" };
        group(text, found, 1) + space
    });
    replace(r"(\\+?)\s", true, &|text, found| pairs(&group(text, found, 1)) + " ");
    replace(r"[\\$.|*+(){^]", true, &|text, found| format!("\\{}", &text[found.range()]));
    replace(r"(?!\\)\?", true, &|_, _| "[^/]".to_string());
    replace(r"^\/", false, &|_, _| "^".to_string());
    replace(r"\/", true, &|_, _| r"\/".to_string());
    // `**/a` also matches `a`
    replace(r"^\^*\\\*\\\*\\\/", false, &|_, _| r"^(?:.*\/)?".to_string());
    // A slash in the middle binds the pattern to the root
    let is_bound = compile(r"\/(?!$)").find(pattern).is_some();
    replace(r"^(?=[^^])", false, &|_, _| {
        if is_bound { "^".to_string() } else { r"(?:^|\/)".to_string() }
    });
    replace(r"\\\/\\\*\\\*(?=\\\/|$)", true, &|text, found| {
        // `a/**/b` also matches `a/b`, `a/**` needs something after the slash
        let is_middle =
            text[..found.start()].encode_utf16().count() + 6 < text.encode_utf16().count();
        if is_middle { r"(?:\/[^\/]+)*".to_string() } else { r"\/.+".to_string() }
    });
    replace(r"(^|[^\\]+)(\\\*)+(?=.+)", true, &|text, found| {
        // JavaScript keeps only the last round of a repeated group
        group(text, found, 1) + &group(text, found, 2).cow_replace(r"\*", r"[^\/]*")
    });
    replace(r"\\\\\\(?=[$.|*+(){^])", true, &|_, _| "\\".to_string());
    replace(r"\\\\", true, &|_, _| "\\".to_string());
    replace(r"(\\)?\[([^\]/]*?)(\\*)($|\])", true, &|text, found| {
        let (range, slashes, close) =
            (group(text, found, 2), group(text, found, 3), group(text, found, 4));
        if found.group(1).is_some() {
            format!("\\[{range}{}{close}", pairs(&slashes))
        } else if close == "]" && slashes.len() % 2 == 0 {
            format!("[{}{slashes}]", without_reversed_ranges(&range))
        } else {
            "[]".to_string()
        }
    });
    replace(r"(?:[^*])$", false, &|text, found| {
        let last = &text[found.range()];
        if last == "/" { "/$".to_string() } else { format!(r"{last}(?=$|\/$)") }
    });
    replace(r"(\^|\\\/)?\\\*$", false, &|text, found| {
        let mut result = match group(text, found, 1).as_str() {
            "" => "[^/]*".to_string(),
            prefix => format!("{prefix}[^/]+"),
        };
        let _ = write!(result, r"(?=$|\/$)");
        result
    });
    source
}

/// Drops ranges such as `z-a`, which would be a syntax error.
fn without_reversed_ranges(range: &str) -> String {
    let mut result = String::with_capacity(range.len());
    let mut end = 0;
    for found in compile("([0-z])-([0-z])").find_iter(range) {
        let text = &range.as_bytes()[found.range()];
        if text[0] > text[2] {
            result.push_str(&range[end..found.start()]);
            end = found.end();
        }
    }
    result.push_str(&range[end..]);
    result
}

#[test]
fn test() {
    crate::eslint_parity::port_cases::test("node_ignore");
}
