//! Glob patterns with the meaning that the npm package `minimatch` gives them.
//!
//! The originals use two versions. Both agree on common patterns, and differ in braces, classes and
//! extglobs such as `!(a|b)`. Pick the one that the original has in its `package.json`:
//!
//! - `Minimatch::version_3`: `eslint-plugin-import`, `eslint-plugin-jsx-a11y`, `eslint-plugin-react`
//! - `Minimatch::version_11`: `eslint`, `eslint-plugin-import-x`

use std::fmt::Write as _;

use super::{super::source_code::is_whitespace, ecma_regex::EcmaRegex};

/// Options of `new Minimatch(pattern, options)` that the originals set.
#[derive(Debug, Clone, Copy, Default)]
#[expect(clippy::struct_excessive_bools, reason = "the package has these options")]
pub struct GlobOptions {
    /// `*` and `**` also match names that start with a dot.
    pub dot: bool,
    /// A leading `#` is a part of the pattern.
    pub nocomment: bool,
    /// A leading `!` is a part of the pattern.
    pub nonegate: bool,
    /// A pattern without a slash matches the last part of a path.
    pub match_base: bool,
    /// Segments with a wildcard match letters of both cases, `nocase` with `nocaseMagicOnly`.
    /// Version 11 only.
    pub nocase: bool,
}

#[derive(Debug, Clone)]
enum Part {
    /// `**`
    GlobStar,
    Text(String),
    /// The pattern for one path segment in version 3, and its source for `make_re`.
    Pattern(EcmaRegex, String),
    /// The same in version 11.
    Items(Vec<Item>),
}

/// A piece of a path segment in version 11.
#[derive(Debug, Clone)]
enum Item {
    Char(char),
    /// `*`
    Star,
    /// `?`
    Any,
    /// `[a-z]`, as a pattern for one character.
    Class(EcmaRegex),
    /// `!(a|b)`, and the same with `?`, `+`, `*` and `@`.
    List(char, Vec<Vec<Item>>),
}

/// A compiled glob pattern.
#[derive(Debug, Clone)]
pub struct Minimatch {
    /// One row of path segments for each way to expand the braces.
    rows: Vec<Vec<Part>>,
    /// The expanded patterns before they are split.
    pub glob_set: Vec<String>,
    pub negate: bool,
    is_comment: bool,
    is_empty: bool,
    dot: bool,
    match_base: bool,
    is_version_3: bool,
}

const NO_DOT: &str = r"(?!\.)";
const STAR: &str = "[^/]*?";
const QUESTION_MARK: &str = "[^/]";

impl Minimatch {
    /// `minimatch` 3, which `eslint-plugin-import`, `eslint-plugin-jsx-a11y` and
    /// `eslint-plugin-react` use.
    pub fn version_3(pattern: &str, options: GlobOptions) -> Self {
        Self::new(pattern.trim_matches(is_whitespace), options, true)
    }

    /// `minimatch` 11, which `eslint` and `eslint-plugin-import-x` use.
    pub fn version_11(pattern: &str, options: GlobOptions) -> Self {
        Self::new(pattern, options, false)
    }

    /// `path.matchesGlob` of Node.js, which `sort-keys-custom-order` calls for `ignore`. It is
    /// `minimatch` with `nocomment` and `nonegate`, and `nocase` where names ignore case.
    pub fn node(pattern: &str) -> Self {
        // Node.js reads `\` as a separator, and drops each `.` between the first and the last segment
        let mut segments: Vec<&str> = pattern.split(['/', '\\']).collect();
        let last = segments.pop();
        let kept = segments.iter().enumerate().filter(|&(at, segment)| at == 0 || *segment != ".");
        let segments: Vec<&str> = kept.map(|(_, segment)| *segment).chain(last).collect();
        let options = GlobOptions {
            nocomment: true,
            nonegate: true,
            nocase: cfg!(any(target_os = "macos", target_os = "windows")),
            ..GlobOptions::default()
        };
        Self::version_11(&segments.join("/"), options)
    }

    fn new(mut pattern: &str, options: GlobOptions, is_version_3: bool) -> Self {
        let mut result = Self {
            rows: vec![],
            glob_set: vec![],
            negate: false,
            is_comment: !options.nocomment && pattern.starts_with('#'),
            is_empty: pattern.is_empty(),
            dot: options.dot,
            match_base: options.match_base,
            is_version_3,
        };
        if result.is_comment || result.is_empty {
            return result;
        }
        while !options.nonegate && pattern.starts_with('!') {
            result.negate = !result.negate;
            pattern = &pattern[1..];
        }
        result.glob_set = expand_braces(pattern, is_version_3);
        for glob in &result.glob_set {
            let mut segments = split_path(glob);
            if !is_version_3 {
                for segment in &mut segments {
                    if matches!(segment.as_str(), r"\." | r"\.\." | r"\.." | r".\.") {
                        segment.retain(|char| char != '\\');
                    }
                }
                simplify(&mut segments);
            }
            let row: Option<Vec<Part>> = segments
                .iter()
                .map(|segment| {
                    if is_version_3 {
                        parse_version_3(segment, options.dot)
                    } else {
                        Some(parse_version_11(segment, options.nocase))
                    }
                })
                .collect();
            result.rows.extend(row);
        }
        result
    }

    /// `minimatch.match(path)`
    pub fn matches(&self, path: &str) -> bool {
        if self.is_comment {
            return false;
        }
        if self.is_empty {
            return path.is_empty();
        }
        let segments = split_path(path);
        let segments: Vec<&str> = segments.iter().map(String::as_str).collect();
        let match_row = if self.is_version_3 { match_version_3 } else { match_version_11 };
        // `matchBase` compares a pattern of one segment with the last name in the path
        let last = segments.iter().rev().find(|segment| !segment.is_empty()).copied().unwrap_or("");
        let matches = |row: &Vec<Part>| {
            if !self.is_version_3 && matches!(row.as_slice(), [Part::Text(text)] if text.is_empty())
            {
                // A pattern such as `a/..`
                path.is_empty()
            } else if self.match_base && row.len() == 1 {
                match_row(&[last], row, self.dot)
            } else {
                match_row(&segments, row, self.dot)
            }
        };
        self.rows.iter().any(matches) != self.negate
    }

    /// `minimatch.makeRe()` of version 3, which treats `**` in another way than `matches`.
    ///
    /// @returns `None` where the original gives `false`, and for version 11, which no rule asks for it.
    pub fn make_re(&self) -> Option<EcmaRegex> {
        if self.rows.is_empty() {
            return None;
        }
        let globstar = if self.dot {
            r"(?:(?!(?:\/|^)(?:\.{1,2})($|\/)).)*?"
        } else {
            r"(?:(?!(?:\/|^)\.).)*?"
        };
        let rows: Vec<String> = self
            .rows
            .iter()
            .map(|row| {
                let parts: Option<Vec<String>> = row
                    .iter()
                    .map(|part| match part {
                        Part::GlobStar => Some(globstar.to_string()),
                        Part::Text(text) => Some(escape_regex(text)),
                        Part::Pattern(_, source) => Some(source.clone()),
                        Part::Items(_) => None,
                    })
                    .collect();
                Some(parts?.join(r"\/"))
            })
            .collect::<Option<_>>()?;
        let mut source = format!("^(?:{})$", rows.join("|"));
        if self.negate {
            source = format!("^(?!{source}).*$");
        }
        EcmaRegex::new(&source, "").ok()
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

/// Joins `**` that follow each other, and resolves `..` after a name.
fn simplify(segments: &mut Vec<String>) {
    let is_absolute = segments.len() > 1 && segments[0].is_empty();
    let mut kept: Vec<String> = vec![];
    for segment in segments.drain(..) {
        let previous = kept.last().map(String::as_str);
        if segment == "**" && previous == Some("**") {
            continue;
        }
        if segment == ".." && previous.is_some_and(|it| !matches!(it, "" | ".." | "." | "**")) {
            kept.pop();
            continue;
        }
        kept.push(segment);
    }
    if kept.is_empty() {
        kept.push(String::new());
    }
    if is_absolute && kept.len() == 1 && kept[0].is_empty() {
        kept.push(String::new());
    }
    *segments = kept;
}

/// Whether `**` stops in front of a name.
fn is_barrier(name: &str, dot: bool) -> bool {
    matches!(name, "." | "..") || (!dot && name.starts_with('.'))
}

/// Compares names one by one, from a row without `**`.
fn match_names(path: &[&str], row: &[Part], dot: bool) -> bool {
    let matches = path.iter().zip(row).all(|(name, part)| match part {
        Part::GlobStar => false,
        Part::Text(text) => text == name,
        Part::Pattern(regex, _) => regex.is_match(name),
        Part::Items(items) => match_items(items, name, dot),
    });
    // A slash at the end of the path leaves one empty name
    let is_end =
        path.len() == row.len() || (path.len() == row.len() + 1 && path[row.len()].is_empty());
    matches && is_end
}

/// Compares a path with a row in version 11, which tries every place for each `**`.
fn match_version_11(path: &[&str], row: &[Part], dot: bool) -> bool {
    let Some(at) = row.iter().position(|part| matches!(part, Part::GlobStar)) else {
        return match_names(path, row, dot);
    };
    let (head, rest) = (&row[..at], &row[at + 1..]);
    if path.len() <= at || !match_names(&path[..at], head, dot) {
        return false;
    }
    let path = &path[at..];
    if rest.is_empty() {
        return !path.iter().any(|name| is_barrier(name, dot));
    }
    for start in 0..path.len() {
        if match_version_11(&path[start..], rest, dot) {
            return true;
        }
        if is_barrier(path[start], dot) {
            return false;
        }
    }
    false
}

/// Compares a path with a row in version 3.
fn match_version_3(path: &[&str], row: &[Part], dot: bool) -> bool {
    let is_globstar = |part: &Part| matches!(part, Part::GlobStar);
    let Some(first) = row.iter().position(is_globstar) else {
        return match_names(path, row, dot);
    };
    let last = row.iter().rposition(is_globstar).unwrap_or(first);
    let (head, tail) = (&row[..first], &row[last + 1..]);
    if !match_names(&path[..first.min(path.len())], head, dot) {
        return false;
    }
    let path = &path[first.min(path.len())..];
    // The part after the last `**` has one place, or two if the path ends with a slash
    let mut tail_length = 0;
    if !tail.is_empty() {
        let Some(start) = path.len().checked_sub(tail.len()) else { return false };
        tail_length = tail.len();
        if !match_names(&path[start..], tail, dot) {
            let ends_with_slash = path.last().is_some_and(|name| name.is_empty());
            if !ends_with_slash || start == 0 || !match_names(&path[start - 1..], tail, dot) {
                return false;
            }
            tail_length += 1;
        }
    }
    if last <= first + 1 {
        let between = &path[..path.len() - tail_length];
        return !path.is_empty() && !between.iter().any(|name| is_barrier(name, dot));
    }
    let sections: Vec<&[Part]> = row[first + 1..last].split(is_globstar).collect();
    let lengths_before = sections.iter().scan(0, |length, section| {
        let before = *length;
        *length += section.len();
        Some(before)
    });
    let mut lengths_before: Vec<usize> = lengths_before.collect();
    // The original reads these sums from the wrong end, which can leave out places at the end
    lengths_before.reverse();
    let end = path.len() - tail_length;
    let sections = sections.into_iter().zip(lengths_before);
    let sections: Vec<Section> = sections
        .map(|(parts, before)| Section { parts, last: end.checked_sub(before + parts.len()) })
        .collect();
    match_sections(path, &sections, 0, tail_length > 0, dot) == Some(true)
}

/// The parts between two `**`.
struct Section<'r> {
    parts: &'r [Part],
    /// The last place in the path where they may start.
    last: Option<usize>,
}

/// Finds places for all sections, in the order of `_matchGlobStarBodySections`.
///
/// @param `start` - Where the first section may start.
/// @returns `None` if the path is too short, after which the original tries no other place.
fn match_sections(
    path: &[&str],
    sections: &[Section],
    start: usize,
    has_tail: bool,
    dot: bool,
) -> Option<bool> {
    let Some((section, rest)) = sections.split_first() else {
        // The original also looks at the names that the last part has matched
        let left = path.get(start..).unwrap_or_default();
        let has_barrier = left.iter().any(|name| is_barrier(name, dot));
        return Some(!has_barrier && (has_tail || !left.is_empty()));
    };
    for at in start..=section.last? {
        let next = at + section.parts.len();
        let matches =
            path.get(at..next).is_some_and(|names| match_names(names, section.parts, dot));
        if matches {
            let found = match_sections(path, rest, next, has_tail, dot);
            if found != Some(false) {
                return found;
            }
        }
        if path.get(at).is_some_and(|name| is_barrier(name, dot)) {
            return Some(false);
        }
    }
    None
}

fn escape_regex(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for char in text.chars() {
        if matches!(
            char,
            '-' | '['
                | ']'
                | '{'
                | '}'
                | '('
                | ')'
                | '*'
                | '+'
                | '?'
                | '.'
                | ','
                | '\\'
                | '^'
                | '$'
                | '|'
                | '#'
        ) || char.is_whitespace()
        {
            escaped.push('\\');
        }
        escaped.push(char);
    }
    escaped
}

fn unescape_glob(glob: &str) -> String {
    let mut chars = glob.chars();
    let mut result = String::with_capacity(glob.len());
    while let Some(char) = chars.next() {
        // A backslash at the end stays
        result.push(if char == '\\' { chars.next().unwrap_or('\\') } else { char });
    }
    result
}

/// A list such as `!(a|b)` that `parse_version_3` has not closed yet.
struct OpenList {
    kind: char,
    /// Where its regular expression starts and ends.
    start: usize,
    end: usize,
}

/// Port of `Minimatch.prototype.parse` in version 3.
///
/// @returns `None` for a segment that can match nothing.
fn parse_version_3(glob: &str, dot: bool) -> Option<Part> {
    if glob == "**" {
        return Some(Part::GlobStar);
    }
    if glob.is_empty() {
        return Some(Part::Text(String::new()));
    }
    let (mut source, has_magic) = translate_version_3(glob, dot, false);
    if !has_magic {
        return Some(Part::Text(unescape_glob(glob)));
    }
    // JavaScript would throw here, and the original then uses a pattern that matches nothing
    let regex = EcmaRegex::new(&format!("^{source}$"), "").or_else(|_| {
        source = "$.".to_string();
        EcmaRegex::new(&source, "")
    });
    regex.ok().map(|regex| Part::Pattern(regex, source))
}

fn open_of(kind: char) -> &'static str {
    if kind == '!' { "(?:(?!(?:" } else { "(?:" }
}

fn translate_version_3(glob: &str, dot: bool, is_sub: bool) -> (String, bool) {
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
                    let (sub, sub_magic) = translate_version_3(&class, dot, true);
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
        let (sub, sub_magic) = if matches!(class.as_str(), "" | "**") {
            // The original reads the first item of something that is no list here
            ("undefined".to_string(), false)
        } else {
            translate_version_3(&class, dot, true)
        };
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
        // An open list around it can have cut the text, and JavaScript allows places past the end
        let cut = |at: usize| re.floor_char_boundary(at.min(re.len()));
        let (start, last, end) = (cut(list.start), cut(list.end - 8), cut(list.end));
        let (before, after) = (&re[..start], &re[end..]);
        let (first, last) = (&re[start..last.max(start)], &re[last..end]);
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
        re.insert_str(0, if dot { r"(?!(?:^|\/)\.{1,2}(?:$|\/))" } else { NO_DOT });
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

/// Reads a segment as version 11 does, which matches it without a regular expression.
fn parse_version_11(glob: &str, nocase: bool) -> Part {
    if glob == "**" {
        return Part::GlobStar;
    }
    if let Some(text) = plain_text(glob) {
        return Part::Text(text);
    }
    let tokens = tokenize(glob, nocase);
    Part::Items(build(&tokens, true).swap_remove(0))
}

/// The text that a segment without wildcards matches.
///
/// Port of `literal` in version 11. It can miss a text, and `match_items` then gives the same result.
fn plain_text(glob: &str) -> Option<String> {
    if matches!(glob, "?()" | "*()" | "+()" | "@()") {
        return Some(glob.to_string());
    }
    let mut text = String::new();
    let mut has_dot_class = false;
    let mut rest = glob;
    while let Some(char) = rest.chars().next() {
        rest = &rest[char.len_utf8()..];
        match char {
            // A backslash at the end stands for itself
            '\\' => {
                let escaped = rest.chars().next();
                text.push(escaped.unwrap_or(char));
                rest = &rest[escaped.map_or(0, char::len_utf8)..];
            }
            '*' | '?' => return None,
            '[' => {
                let Some(end) = simple_class_end(rest) else {
                    text.push(char);
                    continue;
                };
                let body = &rest[..end];
                let body = body.strip_prefix('\\').unwrap_or(body);
                if body.chars().count() != 1 || rest.starts_with(['!', '^']) {
                    return None;
                }
                if body == "." {
                    // A class never stands for the dot at the start of a name
                    if text.is_empty() {
                        return None;
                    }
                    has_dot_class = true;
                }
                text.push_str(body);
                rest = &rest[end + 1..];
            }
            '+' | '@' | '!' if rest.starts_with('(') && rest[1..].contains(')') => return None,
            char => text.push(char),
        }
    }
    (!has_dot_class || !matches!(text.as_str(), "." | "..")).then_some(text)
}

/// Finds the `]` of a class whose `[` is in front of the text, without a look at `[:alpha:]`.
fn simple_class_end(text: &str) -> Option<usize> {
    let mut is_first = true;
    let mut chars = text.char_indices().peekable();
    chars.next_if(|(_, char)| matches!(char, '!' | '^'));
    while let Some((at, char)) = chars.next() {
        if char == ']' && !is_first {
            return Some(at);
        }
        is_first = false;
        if char == '\\' {
            chars.next();
        }
    }
    None
}

#[derive(Debug, Clone)]
enum Token {
    Item(Item),
    /// `!(` and the like.
    Open(char),
    Bar,
    Close,
}

/// A character that stands for itself, or with `nocase` for both of its cases.
fn literal_item(char: char, nocase: bool) -> Item {
    let has_cases = char.to_lowercase().ne(char.to_uppercase());
    if nocase
        && has_cases
        && let Ok(both) = EcmaRegex::new(&format!("^[{}]", escape_class(char)), "iu")
    {
        return Item::Class(both);
    }
    Item::Char(char)
}

fn tokenize(glob: &str, nocase: bool) -> Vec<Token> {
    let mut tokens = vec![];
    let mut rest = glob;
    while let Some(char) = rest.chars().next() {
        if char == '['
            && let Some((class, length)) = parse_class(rest, nocase)
        {
            tokens.push(Token::Item(Item::Class(class)));
            rest = &rest[length..];
            continue;
        }
        rest = &rest[char.len_utf8()..];
        tokens.push(match char {
            '\\' => {
                let escaped = rest.chars().next();
                rest = &rest[escaped.map_or(0, char::len_utf8)..];
                Token::Item(literal_item(escaped.unwrap_or(char), nocase))
            }
            '!' | '?' | '+' | '*' | '@' if rest.starts_with('(') => {
                rest = &rest[1..];
                Token::Open(char)
            }
            '|' => Token::Bar,
            ')' => Token::Close,
            '*' => Token::Item(Item::Star),
            '?' => Token::Item(Item::Any),
            char => Token::Item(literal_item(char, nocase)),
        });
    }
    tokens
}

/// Builds the items of a segment, or of each part of a list.
///
/// A list without `)` is plain text, and so are `|` and `)` outside of a list.
fn build(tokens: &[Token], is_top: bool) -> Vec<Vec<Item>> {
    let mut parts: Vec<Vec<Item>> = vec![vec![]];
    let mut index = 0;
    while let Some(token) = tokens.get(index) {
        let mut items = vec![];
        match token {
            Token::Item(item) => items.push(item.clone()),
            Token::Open(kind) => {
                if let Some(length) = list_length(&tokens[index + 1..]) {
                    let inner = &tokens[index + 1..index + 1 + length];
                    items.push(Item::List(*kind, build(inner, false)));
                    index += length + 1;
                } else {
                    items.extend([Item::Char(*kind), Item::Char('(')]);
                }
            }
            Token::Bar if !is_top => parts.push(vec![]),
            Token::Bar => items.push(Item::Char('|')),
            Token::Close => items.push(Item::Char(')')),
        }
        if let Some(last) = parts.last_mut() {
            last.append(&mut items);
        }
        index += 1;
    }
    parts
}

/// Number of tokens up to the `)` that belongs to a list.
fn list_length(tokens: &[Token]) -> Option<usize> {
    let mut depth = 0;
    tokens.iter().position(|token| {
        match token {
            Token::Open(_) => depth += 1,
            Token::Close if depth == 0 => return true,
            Token::Close => depth -= 1,
            _ => {}
        }
        false
    })
}

/// Reads a class such as `[a-z]` at the start of a text.
///
/// @returns A pattern for one character and the length of the class, or `None` for a `[` that stands
/// for itself.
fn parse_class(text: &str, nocase: bool) -> Option<(EcmaRegex, usize)> {
    let mut index = 1;
    let is_negated = text[index..].starts_with(['!', '^']);
    index += usize::from(is_negated);
    let mut ranges = String::new();
    let mut without = String::new();
    let mut range_start: Option<char> = None;
    let mut is_escaped = false;
    let mut is_first = true;
    let mut is_invalid = false;
    loop {
        let char = text[index..].chars().next()?;
        let next = index + char.len_utf8();
        if char == ']' && !is_first && !is_escaped {
            index = next;
            break;
        }
        is_first = false;
        if char == '\\' && !is_escaped {
            is_escaped = true;
            index = next;
            continue;
        }
        if char == '[' && !is_escaped {
            let named = POSIX.iter().find(|(name, ..)| text[index..].starts_with(name));
            if let Some((name, characters, is_without)) = named {
                // `[a-[:alpha:]]` has no meaning
                is_invalid |= range_start.is_some();
                if *is_without { &mut without } else { &mut ranges }.push_str(characters);
                index += name.len();
                continue;
            }
        }
        is_escaped = false;
        index = next;
        if let Some(start) = range_start.take() {
            if char > start {
                let _ = write!(ranges, "{}-{}", escape_class(start), escape_class(char));
            } else if char == start {
                ranges.push_str(&escape_class(char));
            }
        } else if text[index..].starts_with("-]") {
            let _ = write!(ranges, "{}\\-", escape_class(char));
            index += 1;
        } else if text[index..].starts_with('-') {
            range_start = Some(char);
            index += 1;
        } else {
            ranges.push_str(&escape_class(char));
        }
    }
    let source = if is_invalid || (ranges.is_empty() && without.is_empty()) {
        // Nothing is left, for example of `[z-a]`
        if is_negated && !is_invalid { r"^[\s\S]".to_string() } else { "$.".to_string() }
    } else {
        let (negation, reverse) = if is_negated { ("^", "") } else { ("", "^") };
        let classes = [(ranges, negation), (without, reverse)]
            .into_iter()
            .filter(|(characters, _)| !characters.is_empty())
            .map(|(characters, negation)| format!("[{negation}{characters}]"));
        format!("^(?:{})", classes.collect::<Vec<_>>().join("|"))
    };
    Some((EcmaRegex::new(&source, if nocase { "iu" } else { "u" }).ok()?, index))
}

fn escape_class(char: char) -> String {
    if matches!(char, '[' | ']' | '\\' | '-' | '^') {
        format!("\\{char}")
    } else {
        char.to_string()
    }
}

/// Names in a class, their characters, and whether the class holds all others in place of these.
const POSIX: [(&str, &str, bool); 14] = [
    ("[:alnum:]", r"\p{L}\p{Nl}\p{Nd}", false),
    ("[:alpha:]", r"\p{L}\p{Nl}", false),
    ("[:ascii:]", r"\x00-\x7f", false),
    ("[:blank:]", r"\p{Zs}\t", false),
    ("[:cntrl:]", r"\p{Cc}", false),
    ("[:digit:]", r"\p{Nd}", false),
    ("[:graph:]", r"\p{Z}\p{C}", true),
    ("[:lower:]", r"\p{Ll}", false),
    ("[:print:]", r"\p{C}", true),
    ("[:punct:]", r"\p{P}\p{S}", false),
    ("[:space:]", r"\p{Z}\t\r\n\v\f", false),
    ("[:upper:]", r"\p{Lu}", false),
    ("[:word:]", r"\p{L}\p{Nl}\p{Nd}\p{Pc}", false),
    ("[:xdigit:]", "A-Fa-f0-9", false),
];

/// Whether the items match a whole name.
///
/// It follows `@isaacs/nonrecursive-glob-match`, which version 11 uses: `!(a)` matches each run of
/// characters that is not `a`, whatever comes after it.
fn match_items(items: &[Item], name: &str, dot: bool) -> bool {
    if matches!(name, "" | "." | "..") {
        return false;
    }
    // Only a dot in the pattern matches a dot at the start
    let hides_start = !dot && name.starts_with('.');
    let has_list = items.iter().any(|item| matches!(item, Item::List(..)));
    if !has_list {
        return match_without_lists(items, name, hides_start);
    }
    let mut starts = vec![false; name.len() + 1];
    starts[0] = true;
    let ends = walk(items, name, &starts, hides_start);
    ends[name.len()]
}

/// Whether one item, which is no `*` and no list, matches a character.
fn match_char(item: &Item, char: char) -> bool {
    match item {
        Item::Char(expected) => *expected == char,
        Item::Any => true,
        Item::Class(class) => class.is_match(char.encode_utf8(&mut [0; 4])),
        Item::Star | Item::List(..) => false,
    }
}

/// The fast path for patterns such as `*.js`, which needs no memory.
fn match_without_lists(items: &[Item], name: &str, hides_start: bool) -> bool {
    if hides_start && !matches!(items.first(), Some(Item::Char(_))) {
        return false;
    }
    let (mut item, mut at) = (0, 0);
    // The last `*`, and where it stops. It takes one more character each time the rest fails
    let mut star: Option<(usize, usize)> = None;
    while let Some(char) = name[at..].chars().next() {
        match items.get(item) {
            Some(Item::Star) => {
                star = Some((item, at));
                item += 1;
            }
            Some(other) if match_char(other, char) => {
                item += 1;
                at += char.len_utf8();
            }
            _ => {
                let Some((star_item, star_at)) = star else { return false };
                let next = star_at + name[star_at..].chars().next().map_or(1, char::len_utf8);
                star = Some((star_item, next));
                (item, at) = (star_item + 1, next);
            }
        }
    }
    items[item..].iter().all(|item| matches!(item, Item::Star))
}

/// Finds every place where the items can end, if they start at one of the given places.
///
/// @param `starts` - One entry for each byte offset, and one for the end of the name.
/// @param `hides_start` - No wildcard matches the first character.
fn walk(items: &[Item], name: &str, starts: &[bool], hides_start: bool) -> Vec<bool> {
    let mut places = starts.to_vec();
    for item in items {
        let mut ends = vec![false; places.len()];
        match item {
            Item::Star => {
                // It cannot even match nothing in front of a hidden dot
                let mut is_reached = false;
                for (at, end) in ends.iter_mut().enumerate() {
                    is_reached |= places[at] && !(hides_start && at == 0);
                    *end = is_reached && name.is_char_boundary(at);
                }
            }
            Item::List(kind, parts) => match kind {
                '!' => {
                    for at in (0..places.len()).filter(|at| places[*at]) {
                        let mut start = vec![false; places.len()];
                        start[at] = true;
                        let excluded = walk_parts(parts, name, &start, false);
                        for end in (at..ends.len()).filter(|end| name.is_char_boundary(*end)) {
                            let is_hidden = hides_start && at == 0 && end > 0;
                            ends[end] |= !excluded[end] && !is_hidden;
                        }
                    }
                }
                '@' => ends = walk_parts(parts, name, &places, hides_start),
                '?' => {
                    ends = walk_parts(parts, name, &places, hides_start);
                    add(&mut ends, &places);
                }
                // `*` and `+` go on from each end until they find no new one
                kind => {
                    let mut round = walk_parts(parts, name, &places, hides_start);
                    while add(&mut ends, &round) {
                        round = walk_parts(parts, name, &round, hides_start);
                    }
                    if *kind == '*' {
                        add(&mut ends, &places);
                    }
                }
            },
            item => {
                for (at, char) in name.char_indices().filter(|(at, _)| places[*at]) {
                    let is_hidden = hides_start && at == 0 && !matches!(item, Item::Char(_));
                    if !is_hidden && match_char(item, char) {
                        ends[at + char.len_utf8()] = true;
                    }
                }
            }
        }
        places = ends;
    }
    places
}

/// Where any part of a list can end.
fn walk_parts(parts: &[Vec<Item>], name: &str, starts: &[bool], hides_start: bool) -> Vec<bool> {
    let mut ends = vec![false; starts.len()];
    for part in parts {
        add(&mut ends, &walk(part, name, starts, hides_start));
    }
    ends
}

/// Adds places to a list.
///
/// @returns Whether one of them is new.
fn add(places: &mut [bool], others: &[bool]) -> bool {
    let mut is_new = false;
    for (place, other) in places.iter_mut().zip(others) {
        is_new |= *other && !*place;
        *place |= *other;
    }
    is_new
}

/// Marks a `}` that has no meaning, so that the next pass skips it.
const CLOSED: char = '\u{1}';

/// Expands `{a,b}` and `{1..3}` the way the npm package `brace-expansion` does.
/// `minimatch.braceExpand(pattern)` of version 11: the patterns that `{a,b}` stands for.
pub fn brace_expand(pattern: &str) -> Vec<String> {
    expand_braces(pattern, false)
}

fn expand_braces(pattern: &str, is_version_3: bool) -> Vec<String> {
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
    let double = if is_version_3 { "\\" } else { "\\\\" };
    let expanded = if is_version_3 {
        expand_version_3(&masked, true)
    } else {
        expand_version_11(&masked, true)
    };
    let mut expanded: Vec<String> = expanded
        .into_iter()
        .map(|glob| {
            let mut result = String::with_capacity(glob.len());
            for char in glob.chars() {
                match char {
                    '\u{2}' => result.push_str(double),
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
    if !is_version_3 {
        let mut seen = rustc_hash::FxHashSet::default();
        expanded.retain(|glob| seen.insert(glob.clone()));
    }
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
///
/// @param `allows_plus` - Whether a number can start with `+`, as in version 11.
fn sequence(body: &str, allows_plus: bool) -> Option<Vec<String>> {
    let parts: Vec<&str> = body.split("..").collect();
    let ([start, end] | [start, end, _]) = parts.as_slice() else { return None };
    let is_number = |text: &str| {
        let digits =
            text.strip_prefix('-').or_else(|| text.strip_prefix('+').filter(|_| allows_plus));
        let digits = digits.unwrap_or(text);
        !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
    };
    let is_letter = |text: &str| text.len() == 1 && text.as_bytes()[0].is_ascii_alphabetic();
    let is_numeric = is_number(start) && is_number(end);
    let step = parts.get(2).copied().unwrap_or("1");
    let is_known = is_numeric || (is_letter(start) && is_letter(end));
    if !is_number(step) || !is_known {
        return None;
    }
    let value = |text: &str| {
        if is_numeric { text.parse::<i64>().ok() } else { Some(i64::from(text.as_bytes()[0])) }
    };
    let (from, to) = (value(start)?, value(end)?);
    let step = usize::try_from(step.parse::<i64>().ok()?.unsigned_abs().max(1)).ok()?;
    let is_padded = |text: &str| {
        let digits = text.strip_prefix('-').unwrap_or(text);
        digits.len() > 1 && digits.starts_with('0')
    };
    let width = start.len().max(end.len());
    let pads = is_numeric && (is_padded(start) || is_padded(end));
    let write = |number: i64| {
        if !is_numeric {
            // A backslash between `A` and `z` disappears
            let letter = u8::try_from(number).ok().filter(|byte| *byte != b'\\');
            return letter.map_or_default(|byte| char::from(byte).to_string());
        }
        if !pads {
            return number.to_string();
        }
        let digits = number.unsigned_abs().to_string();
        let sign = if number < 0 { "-" } else { "" };
        format!("{sign}{}{digits}", "0".repeat(width.saturating_sub(digits.len() + sign.len())))
    };
    let numbers: Box<dyn Iterator<Item = i64>> =
        if from <= to { Box::new(from..=to) } else { Box::new((to..=from).rev()) };
    Some(numbers.step_by(step).take(MOST_EXPANSIONS).map(write).collect())
}

/// `/,(?!,).*\}/`: whether a list can still follow, as in `{a},b}`.
fn is_list_after(text: &str) -> bool {
    text.split(['\n', '\r', '\u{2028}', '\u{2029}']).any(|line| {
        let end = line.rfind('}').unwrap_or(0);
        line[..end].match_indices(',').any(|(at, _)| !line[at + 1..].starts_with(','))
    })
}

fn embrace(texts: Vec<String>) -> Vec<String> {
    texts.into_iter().map(|text| format!("{{{text}}}")).collect()
}

/// `brace-expansion` 1, which version 3 uses.
fn expand_version_3(text: &str, is_top: bool) -> Vec<String> {
    let Some((before, body, after)) = balanced(text) else { return vec![text.to_string()] };
    if before.ends_with('$') {
        return vec![text.to_string()];
    }
    let expand_after =
        || if after.is_empty() { vec![String::new()] } else { expand_version_3(after, false) };
    let sequence = sequence(body, false);
    let is_sequence = sequence.is_some();
    let items = if let Some(sequence) = sequence {
        sequence
    } else if body.contains(',') {
        let mut parts = comma_parts(body);
        if let [part] = parts.as_slice() {
            // `x{{a,b}}y` keeps its outer braces
            parts = embrace(expand_version_3(part, false));
            if let [part] = parts.as_slice() {
                let after = expand_after();
                return after.iter().map(|after| format!("{before}{part}{after}")).collect();
            }
        }
        parts.iter().flat_map(|part| expand_version_3(part, false)).collect()
    } else if is_list_after(after) {
        // This `}` is plain text
        return expand_version_3(&format!("{before}{{{body}{CLOSED}{after}"), true);
    } else {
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

/// `brace-expansion` 5, which version 11 uses. It follows bash more closely.
fn expand_version_11(text: &str, mut is_top: bool) -> Vec<String> {
    let mut text = text.to_string();
    // What the part in front of `text` expands to
    let mut expanded = vec![String::new()];
    // Plain text that goes in front of the next part
    let mut pending = String::new();
    let mut is_first = true;
    let mut drops_empty = false;
    loop {
        let Some((before, body, after)) = balanced(&text) else {
            return combine(&expanded, &format!("{pending}{text}"), &[String::new()], drops_empty);
        };
        let prefix = format!("{pending}{before}");
        let whole = format!("{prefix}{{{body}}}");
        let sequence = sequence(body, true);
        let is_sequence = sequence.is_some();
        let (prefix, values) = if before.ends_with('$') {
            is_first = false;
            (whole, vec![String::new()])
        } else if let Some(sequence) = sequence {
            (prefix, sequence)
        } else if body.contains(',') {
            let mut parts = comma_parts(body);
            let is_nested = parts.len() == 1;
            if is_nested {
                parts = embrace(expand_version_11(&parts[0], false));
            }
            if !is_nested || parts.len() > 1 {
                parts = parts.iter().flat_map(|part| expand_version_11(part, false)).collect();
            }
            (prefix, parts)
        } else {
            let content = content_of(body);
            if !after.is_empty() && content != Content::Dots {
                if is_list_after(after) {
                    // This `}` is plain text
                    text = format!("{before}{{{body}{CLOSED}{after}");
                    is_top = true;
                    continue;
                }
                if let Some(end) = end_of_outer(after) {
                    is_first = false;
                    pending = format!("{whole}{}", &after[..=end]);
                    text = after[end + 1..].to_string();
                    continue;
                }
            }
            is_first = false;
            if content != Content::Sequence {
                pending = whole;
                text = after.to_string();
                continue;
            }
            (prefix, embrace(expand_version_11(body, false)))
        };
        if is_first {
            drops_empty = is_top && !is_sequence;
            is_first = false;
        }
        pending.clear();
        expanded = combine(&expanded, &prefix, &values, drops_empty && after.is_empty());
        if after.is_empty() {
            return expanded;
        }
        text = after.to_string();
    }
}

fn combine(starts: &[String], middle: &str, ends: &[String], drops_empty: bool) -> Vec<String> {
    let mut combined = vec![];
    for start in starts {
        for end in ends {
            let text = format!("{start}{middle}{end}");
            if !drops_empty || !text.is_empty() {
                combined.push(text);
            }
        }
    }
    combined.truncate(MOST_EXPANSIONS);
    combined
}

/// The limit of `brace-expansion`.
const MOST_EXPANSIONS: usize = 100_000;

/// What braces hold that have no list and no sequence of their own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Content {
    Text,
    /// `..` outside of inner braces. Bash leaves all of it alone.
    Dots,
    /// Inner braces with a sequence, as in `{a{1..2}}`.
    Sequence,
}

/// Braces that `content_of` has not closed yet.
#[derive(Default)]
struct Braces {
    start: usize,
    is_variable: bool,
    has_child: bool,
    has_dots: bool,
    has_sequence: bool,
}

/// Whether `..` starts here. It does not count right in front of `}`.
fn is_separator(text: &[u8], at: usize) -> bool {
    let next = text.get(at + 2).map(|byte| char::from(*byte));
    text[at..].starts_with(b"..") && !matches!(next, Some('}' | CLOSED))
}

fn content_of(body: &str) -> Content {
    let bytes = body.as_bytes();
    let mut open: Vec<Braces> = vec![];
    let mut has_sequence = false;
    for (at, byte) in bytes.iter().enumerate() {
        match byte {
            b'{' => {
                if let Some(parent) = open.last_mut() {
                    parent.has_child = true;
                }
                let is_variable = at > 0 && bytes[at - 1] == b'$';
                open.push(Braces { start: at, is_variable, ..Braces::default() });
            }
            b'}' => {
                let Some(braces) = open.pop() else { continue };
                let expands = !braces.is_variable
                    && if braces.has_child {
                        !braces.has_dots && braces.has_sequence
                    } else {
                        braces.has_dots && sequence(&body[braces.start + 1..at], true).is_some()
                    };
                match open.last_mut() {
                    Some(parent) => parent.has_sequence |= expands,
                    None => has_sequence |= expands,
                }
            }
            b'.' if is_separator(bytes, at) => match open.last_mut() {
                Some(braces) => braces.has_dots = true,
                None if at + 2 < bytes.len() => return Content::Dots,
                None => {}
            },
            _ => {}
        }
    }
    if has_sequence { Content::Sequence } else { Content::Text }
}

/// Finds a `}` that closes a group which bash sees as longer, such as the last one of `{a}..b}`.
fn end_of_outer(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut depth = 0;
    let mut is_separated = false;
    for (at, byte) in bytes.iter().enumerate() {
        match byte {
            b'{' => depth += 1,
            b'}' if depth > 0 => depth -= 1,
            b'}' if is_separated => return Some(at),
            b',' if depth == 0 => is_separated = true,
            b'.' if depth == 0 => is_separated |= is_separator(bytes, at),
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod test {
    use serde::Deserialize;

    use super::*;

    /// One line of the file. A version that throws for the pattern has no results.
    #[derive(Deserialize)]
    struct Case {
        pattern: String,
        options: CaseOptions,
        paths: Vec<String>,
        version_3: Option<Vec<bool>>,
        /// `makeRe()` of version 3
        regex: Option<Vec<bool>>,
        version_11: Option<Vec<bool>>,
    }

    #[derive(Deserialize, Default, Debug)]
    #[serde(rename_all = "camelCase", default)]
    struct CaseOptions {
        dot: bool,
        nocomment: bool,
        nonegate: bool,
        match_base: bool,
    }

    /// `tasks/eslint_parity/record-minimatch.mjs` writes what both npm versions say about random
    /// patterns. `MINIMATCH_CASES` names another file of that form.
    #[test]
    fn globs_match_what_minimatch_matches() {
        let file = std::env::var("MINIMATCH_CASES").unwrap_or_else(|_| {
            format!("{}/eslint_parity_files/minimatch.jsonl", env!("CARGO_MANIFEST_DIR"))
        });
        let mut wrong = vec![];
        let mut count = 0;
        for line in std::fs::read_to_string(file).unwrap().lines() {
            let case: Case = serde_json::from_str(line).unwrap();
            let CaseOptions { dot, nocomment, nonegate, match_base } = case.options;
            let options =
                GlobOptions { dot, nocomment, nonegate, match_base, ..GlobOptions::default() };
            let version_3 = Minimatch::version_3(&case.pattern, options);
            let version_11 = Minimatch::version_11(&case.pattern, options);
            let regex = version_3.make_re();
            for (index, path) in case.paths.iter().enumerate() {
                let results = [
                    ("version 3", &case.version_3, version_3.matches(path)),
                    ("regex", &case.regex, regex.as_ref().is_some_and(|it| it.is_match(path))),
                    ("version 11", &case.version_11, version_11.matches(path)),
                ];
                for (name, expected, actual) in results {
                    let Some(expected) = expected else { continue };
                    count += 1;
                    if expected[index] != actual {
                        wrong.push(format!(
                            "{name}: `{}` {options:?} `{path}` should be {}",
                            case.pattern, expected[index]
                        ));
                    }
                }
            }
        }
        wrong.sort_by_key(|text| (text.len(), text.clone()));
        wrong.dedup();
        let shown = wrong[..wrong.len().min(60)].join("\n");
        assert!(wrong.is_empty(), "{} of {count} differ\n{shown}", wrong.len());
    }
}

#[test]
fn test() {
    crate::eslint_parity::port_cases::test("minimatch");
}
