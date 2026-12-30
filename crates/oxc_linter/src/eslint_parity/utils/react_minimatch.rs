//! Glob patterns with the meaning that version 3 of the npm package `minimatch` gives them.
//!
//! `eslint-plugin-react` matches the names of props with it. The functions are those of the port for
//! `eslint-plugin-import`, without the options and versions that this plugin does not use.

use std::fmt::Write as _;

use super::{ecma_regex::EcmaRegex, react::is_js_space};

/// A compiled glob pattern.
#[derive(Debug, Clone)]
pub struct Glob {
    /// One row of path segments for each way to expand the braces.
    rows: Vec<Vec<Part>>,
    is_negated: bool,
}

#[derive(Debug, Clone)]
enum Part {
    /// `**`
    GlobStar,
    Text(String),
    /// The pattern for one path segment.
    Pattern(EcmaRegex),
}

const NO_DOT: &str = r"(?!\.)";
const STAR: &str = "[^/]*?";
const QUESTION_MARK: &str = "[^/]";

impl Glob {
    pub fn new(pattern: &str) -> Self {
        let is_comment = pattern.starts_with('#');
        let pattern = pattern.trim_matches(is_js_space);
        // A pattern that is a comment or holds nothing matches no name
        if is_comment || pattern.is_empty() || pattern.starts_with('#') {
            return Self { rows: vec![], is_negated: false };
        }
        let glob = pattern.trim_start_matches('!');
        let rows = expand_braces(glob)
            .iter()
            .filter_map(|glob| split_path(glob).iter().map(|segment| parse(segment)).collect())
            .collect();
        Self { rows, is_negated: (pattern.len() - glob.len()) % 2 == 1 }
    }

    /// `minimatch(name, pattern)`.
    pub fn matches(&self, name: &str) -> bool {
        let path = split_path(name);
        let path: Vec<&str> = path.iter().map(String::as_str).collect();
        self.rows.iter().any(|row| match_segments(&path, row)) != self.is_negated
    }
}

/// Splits at slashes, where several in a row count as one.
fn split_path(path: &str) -> Vec<String> {
    let mut segments = vec![String::new()];
    let mut was_slash = false;
    for char in path.chars() {
        if char == '/' {
            if !was_slash {
                segments.push(String::new());
            }
        } else if let Some(last) = segments.last_mut() {
            last.push(char);
        }
        was_slash = char == '/';
    }
    segments
}

fn match_segments(path: &[&str], row: &[Part]) -> bool {
    let is_barrier = |segment: &str| segment.starts_with('.');
    let mut index = 0;
    while index < path.len() && index < row.len() {
        let matches = match &row[index] {
            Part::GlobStar => {
                let rest = &row[index + 1..];
                if rest.is_empty() {
                    return !path[index..].iter().any(|segment| is_barrier(segment));
                }
                for start in index..path.len() {
                    if match_segments(&path[start..], rest) {
                        return true;
                    }
                    if is_barrier(path[start]) {
                        break;
                    }
                }
                return false;
            }
            Part::Text(text) => text == path[index],
            Part::Pattern(regex) => regex.is_match(path[index]),
        };
        if !matches {
            return false;
        }
        index += 1;
    }
    // A slash at the end of the path leaves one empty segment
    index == row.len()
        && (index == path.len() || (index + 1 == path.len() && path[index].is_empty()))
}

fn unescape_glob(glob: &str) -> String {
    let mut chars = glob.chars();
    let mut result = String::with_capacity(glob.len());
    while let Some(char) = chars.next() {
        if char == '\\' { result.extend(chars.next()) } else { result.push(char) }
    }
    result
}

/// A list such as `!(a|b)` that `parse` has not closed yet.
struct OpenList {
    kind: char,
    /// Where its regular expression starts and ends.
    start: usize,
    end: usize,
}

/// Port of `Minimatch.prototype.parse`.
///
/// @returns `None` for a segment that can match nothing.
fn parse(glob: &str) -> Option<Part> {
    if glob == "**" {
        return Some(Part::GlobStar);
    }
    if glob.is_empty() {
        return Some(Part::Text(String::new()));
    }
    let (source, has_magic) = translate(glob, false);
    if !has_magic {
        return Some(Part::Text(unescape_glob(glob)));
    }
    // JavaScript would throw here, and the original then uses a pattern that matches nothing
    let regex = EcmaRegex::new(&format!("^{source}$"), "").or_else(|_| EcmaRegex::new("$.", ""));
    regex.ok().map(Part::Pattern)
}

fn open_of(kind: char) -> &'static str {
    if kind == '!' { "(?:(?!(?:" } else { "(?:" }
}

fn translate(glob: &str, is_sub: bool) -> (String, bool) {
    const SPECIAL: &str = "().*{}+?[]^$\\!";
    let chars: Vec<char> = glob.chars().collect();
    let mut re = String::new();
    let mut has_magic = false;
    let mut escaping = false;
    let mut lists: Vec<OpenList> = vec![];
    let mut negative_lists: Vec<OpenList> = vec![];
    let mut state: Option<char> = None;
    let mut in_class = false;
    let (mut class_start, mut re_class_start) = (0, 0);
    let clear = |state: &mut Option<char>, re: &mut String, has_magic: &mut bool| match state.take()
    {
        Some('*') => {
            re.push_str(STAR);
            *has_magic = true;
        }
        Some('?') => {
            re.push_str(QUESTION_MARK);
            *has_magic = true;
        }
        Some(other) => {
            re.push('\\');
            re.push(other);
        }
        None => {}
    };
    for (index, &char) in chars.iter().enumerate() {
        if escaping && SPECIAL.contains(char) {
            re.push('\\');
            re.push(char);
            escaping = false;
            continue;
        }
        match char {
            '\\' => {
                clear(&mut state, &mut re, &mut has_magic);
                escaping = true;
            }
            '?' | '*' | '+' | '@' | '!' => {
                if in_class {
                    let is_negation = char == '!' && index == class_start + 1;
                    re.push(if is_negation { '^' } else { char });
                    continue;
                }
                if char == '*' && state == Some('*') {
                    continue;
                }
                clear(&mut state, &mut re, &mut has_magic);
                state = Some(char);
            }
            '(' => {
                if in_class {
                    re.push('(');
                    continue;
                }
                let Some(kind) = state.take() else {
                    re.push_str("\\(");
                    continue;
                };
                lists.push(OpenList { kind, start: re.len(), end: 0 });
                re.push_str(open_of(kind));
            }
            ')' => {
                if in_class || lists.is_empty() {
                    re.push_str("\\)");
                    continue;
                }
                clear(&mut state, &mut re, &mut has_magic);
                has_magic = true;
                let Some(mut list) = lists.pop() else { continue };
                re.push_str(match list.kind {
                    '!' => "))[^/]*?)",
                    '?' => ")?",
                    '+' => ")+",
                    '*' => ")*",
                    _ => ")",
                });
                list.end = re.len();
                if list.kind == '!' {
                    negative_lists.push(list);
                }
            }
            '|' => {
                if in_class || lists.is_empty() || escaping {
                    re.push_str("\\|");
                    escaping = false;
                    continue;
                }
                clear(&mut state, &mut re, &mut has_magic);
                re.push('|');
            }
            '[' => {
                clear(&mut state, &mut re, &mut has_magic);
                if in_class {
                    re.push_str("\\[");
                    continue;
                }
                in_class = true;
                class_start = index;
                re_class_start = re.len();
                re.push('[');
            }
            ']' => {
                if index == class_start + 1 || !in_class {
                    re.push_str("\\]");
                    escaping = false;
                    continue;
                }
                in_class = false;
                let class: String = chars[class_start + 1..index].iter().collect();
                if EcmaRegex::new(&format!("[{class}]"), "").is_err() {
                    let (sub, sub_magic) = translate(&class, true);
                    re.truncate(re_class_start);
                    let _ = write!(re, "\\[{sub}\\]");
                    has_magic |= sub_magic;
                    continue;
                }
                has_magic = true;
                re.push(']');
            }
            char => {
                clear(&mut state, &mut re, &mut has_magic);
                if escaping {
                    escaping = false;
                } else if SPECIAL.contains(char) && !(char == '^' && in_class) {
                    re.push('\\');
                }
                re.push(char);
            }
        }
    }
    if in_class {
        let class: String = chars[class_start + 1..].iter().collect();
        let (sub, sub_magic) = translate(&class, true);
        re.truncate(re_class_start);
        let _ = write!(re, "\\[{sub}");
        has_magic |= sub_magic;
    }
    // A list without `)` is plain text
    while let Some(list) = lists.pop() {
        let tail = escape_pipes(&re[list.start + open_of(list.kind).len()..]);
        let start = match list.kind {
            '*' => STAR.to_string(),
            '?' => QUESTION_MARK.to_string(),
            kind => format!("\\{kind}"),
        };
        has_magic = true;
        re.truncate(list.start);
        let _ = write!(re, "{start}\\({tail}");
    }
    clear(&mut state, &mut re, &mut has_magic);
    if escaping {
        re.push_str("\\\\");
    }
    let needs_start = re.starts_with(['[', '.', '(']);
    // JavaScript cannot look behind here, so what follows `!(a)` goes into its lookahead
    for list in negative_lists.iter().rev() {
        let (before, rest) = re.split_at(list.start);
        let (first, rest) = rest.split_at(list.end - 8 - list.start);
        let (last, after) = rest.split_at(8);
        let mut clean_after = after.to_string();
        for _ in 0..before.matches('(').count() {
            if let Some(at) = clean_after.find(')') {
                let has_suffix = clean_after[at + 1..].starts_with(['+', '*', '?']);
                clean_after.replace_range(at..at + 1 + usize::from(has_suffix), "");
            }
        }
        let dollar = if clean_after.is_empty() && !is_sub { "$" } else { "" };
        re = format!("{before}{first}{clean_after}{dollar}{last}{after}");
    }
    if !re.is_empty() && has_magic {
        re.insert_str(0, "(?=.)");
    }
    if needs_start && !glob.starts_with('.') {
        re.insert_str(0, NO_DOT);
    }
    (re, has_magic)
}

/// Puts a backslash in front of each `|` that has none.
fn escape_pipes(text: &str) -> String {
    let mut result = String::new();
    let mut slashes = 0;
    for char in text.chars() {
        if char == '|' && slashes % 2 == 0 {
            result.push('\\');
        }
        slashes = if char == '\\' { slashes + 1 } else { 0 };
        result.push(char);
    }
    result
}

/// Marks a `}` that has no meaning, so that the next pass skips it.
const CLOSED: char = '\u{1}';

/// Expands `{a,b}` and `{1..3}` the way the npm package `brace-expansion` does.
fn expand_braces(pattern: &str) -> Vec<String> {
    if !has_braces(pattern) {
        return vec![pattern.to_string()];
    }
    // Escaped characters get a code of their own, so that they do not look like braces
    let mut masked = String::new();
    let mut chars = pattern
        .strip_prefix("{}")
        .map_or(pattern, |rest| {
            masked.push_str("\u{3}\u{4}");
            rest
        })
        .chars();
    while let Some(char) = chars.next() {
        if char != '\\' {
            masked.push(char);
            continue;
        }
        match chars.next() {
            Some('\\') => masked.push('\u{2}'),
            Some('{') => masked.push('\u{3}'),
            Some('}') => masked.push('\u{4}'),
            Some(',') => masked.push('\u{5}'),
            Some('.') => masked.push('\u{6}'),
            other => {
                masked.push('\\');
                masked.extend(other);
            }
        }
    }
    let expanded: Vec<String> = expand(&masked, true)
        .into_iter()
        .map(|glob| {
            let mut result = String::with_capacity(glob.len());
            for char in glob.chars() {
                match char {
                    '\u{2}' => result.push('\\'),
                    '\u{3}' => result.push('{'),
                    '\u{4}' | CLOSED => result.push('}'),
                    '\u{5}' => result.push(','),
                    '\u{6}' => result.push('.'),
                    char => result.push(char),
                }
            }
            result
        })
        .collect();
    expanded
}

/// `/\{(?:(?!\{).)*\}/`
fn has_braces(pattern: &str) -> bool {
    pattern.match_indices('{').any(|(at, _)| {
        let rest = &pattern[at + 1..];
        rest.find('}').is_some_and(|end| !rest[..end].contains('{'))
    })
}

/// Finds the first pair of braces that belong together: the part before, inside and after.
fn balanced(text: &str) -> Option<(&str, &str, &str)> {
    let mut open: Vec<usize> = vec![];
    let mut outer: Option<(usize, usize)> = None;
    for (at, char) in text.char_indices() {
        if char == '{' {
            open.push(at);
        } else if char == '}'
            && let Some(start) = open.pop()
        {
            if open.is_empty() {
                outer = Some((start, at));
                break;
            }
            // Without a partner for the outer brace, the leftmost closed pair counts
            if outer.is_none_or(|(known, _)| start < known) {
                outer = Some((start, at));
            }
        }
    }
    let (start, end) = outer?;
    Some((&text[..start], &text[start + 1..end], &text[end + 1..]))
}

/// Splits at commas that are not in inner braces.
fn comma_parts(text: &str) -> Vec<String> {
    let mut parts = vec![String::new()];
    let mut rest = text;
    while let Some((before, body, after)) = balanced(rest) {
        push_split(&mut parts, before);
        if let Some(last) = parts.last_mut() {
            let _ = write!(last, "{{{body}}}");
        }
        rest = after;
    }
    push_split(&mut parts, rest);
    parts
}

fn push_split(parts: &mut Vec<String>, text: &str) {
    for (index, part) in text.split(',').enumerate() {
        if index > 0 {
            parts.push(String::new());
        }
        if let Some(last) = parts.last_mut() {
            last.push_str(part);
        }
    }
}

/// Reads `1..5`, `a..e` and `1..9..2`.
fn sequence(body: &str) -> Option<Vec<String>> {
    let parts: Vec<&str> = body.split("..").collect();
    let ([start, end] | [start, end, _]) = parts.as_slice() else { return None };
    let step = parts.get(2).map(|step| step.parse::<i64>()).transpose().ok()?;
    let is_digits = |text: &str| {
        let digits = text.strip_prefix('-').unwrap_or(text);
        !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
    };
    let is_letter = |text: &str| text.len() == 1 && text.as_bytes()[0].is_ascii_alphabetic();
    let is_numeric = is_digits(start) && is_digits(end);
    if !(is_numeric || (is_letter(start) && is_letter(end))) {
        return None;
    }
    let value = |text: &str| {
        if is_numeric { text.parse::<i64>().ok() } else { Some(i64::from(text.as_bytes()[0])) }
    };
    let (from, to) = (value(start)?, value(end)?);
    let step = step.map_or(1, |step| step.abs().max(1));
    let is_padded = |text: &str| {
        text.trim_start_matches('-').starts_with('0') && text.trim_start_matches('-').len() > 1
    };
    let width = start.len().max(end.len());
    let pads = is_numeric && (is_padded(start) || is_padded(end));
    let mut values = vec![];
    let mut current = from;
    while if from <= to { current <= to } else { current >= to } {
        values.push(if !is_numeric {
            u8::try_from(current)
                .map_or_else(|_| String::new(), |byte| char::from(byte).to_string())
        } else if pads {
            let digits = current.abs().to_string();
            let sign = if current < 0 { "-" } else { "" };
            format!("{sign}{}{digits}", "0".repeat(width.saturating_sub(digits.len() + sign.len())))
        } else {
            current.to_string()
        });
        current += if from <= to { step } else { -step };
    }
    Some(values)
}

fn expand(text: &str, is_top: bool) -> Vec<String> {
    let Some((before, body, after)) = balanced(text) else { return vec![text.to_string()] };
    let expand_after = || if after.is_empty() { vec![String::new()] } else { expand(after, false) };
    if before.ends_with('$') {
        return expand_after().iter().map(|after| format!("{before}{{{body}}}{after}")).collect();
    }
    let sequence = sequence(body);
    let is_sequence = sequence.is_some();
    let items = if let Some(sequence) = sequence {
        sequence
    } else if body.contains(',') {
        let parts = comma_parts(body);
        if let [part] = parts.as_slice() {
            // `x{{a,b}}y` keeps its outer braces
            let inner: Vec<String> =
                expand(part, false).iter().map(|part| format!("{{{part}}}")).collect();
            if let [inner] = inner.as_slice() {
                return expand_after()
                    .iter()
                    .map(|after| format!("{before}{inner}{after}"))
                    .collect();
            }
            inner
        } else {
            parts.iter().flat_map(|part| expand(part, false)).collect()
        }
    } else {
        // `{a},b}` can still hold a list if this `}` is plain text
        let is_list_after = after
            .match_indices(',')
            .any(|(at, _)| !after[at + 1..].starts_with(',') && after[at + 1..].contains('}'));
        if is_list_after {
            return expand(&format!("{before}{{{body}{CLOSED}{after}"), false);
        }
        return vec![text.to_string()];
    };
    let after = expand_after();
    let mut expanded = vec![];
    for item in &items {
        for after in &after {
            let expansion = format!("{before}{item}{after}");
            if !is_top || is_sequence || !expansion.is_empty() {
                expanded.push(expansion);
            }
        }
    }
    expanded
}
