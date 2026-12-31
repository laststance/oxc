//! `path.matchesGlob` of Node.js, which `sort-keys-custom-order` calls for `ignore`.
//!
//! Node.js brings `minimatch` 10 along. It reads `!(a)*` and the like in another way than version 11
//! does. Node.js also asks it for `optimizationLevel: 2`, which rewrites the pattern first.

use cow_utils::CowUtils;

use super::{
    super::source_code::is_whitespace,
    ecma_regex::EcmaRegex,
    minimatch::{Braces, Part, expand_braces, match_version_3, parse_version_11, split_path},
};

/// Whether names that differ in casing alone are the same.
const IGNORES_CASING: bool = cfg!(any(target_os = "macos", target_os = "windows"));

/// `path.matchesGlob(path, pattern)`
///
/// @param `path` - One that `path.relative` gives for a file, so it has no `.` and no empty names.
pub fn matches_glob(path: &str, pattern: &str) -> bool {
    // A pattern has no escapes, because it can have the separators of Windows
    let pattern = pattern.cow_replace('\\', "/");
    let rows = expand_braces(&pattern, Braces::Node).iter().map(|glob| split_path(glob)).collect();
    let path: Vec<&str> = path.split('/').collect();
    join_rows(simplify(rows)).iter().any(|row| {
        let row: Vec<Part> = row.iter().map(|segment| parse_segment(segment)).collect();
        match_version_3(&path, &row, false)
    })
}

/// `firstPhasePreProcess`, which resolves `..` and `.`.
fn simplify(mut rows: Vec<Vec<String>>) -> Vec<Vec<String>> {
    let find =
        |row: &[String], from: usize, wanted: &str| (from..row.len()).find(|&at| row[at] == wanted);
    let is_name = |segment: &String| !matches!(segment.as_str(), "" | "." | "..");
    loop {
        let before = rows.clone();
        let mut index = 0;
        while index < rows.len() {
            let mut row = std::mem::take(&mut rows[index]);
            let mut from = 0;
            while let Some(star) = find(&row, from, "**") {
                while row.get(star + 1).is_some_and(|next| next == "**") {
                    row.remove(star);
                }
                from = star + 1;
                // `**/../a/b` stands for `../a/b` and `**/a/b`
                if row.get(star + 1).is_some_and(|next| next == "..")
                    && row.get(star + 2..star + 4).is_some_and(|names| names.iter().all(is_name))
                {
                    let mut other = row.clone();
                    other.remove(star + 1);
                    rows.push(other);
                    row.remove(star);
                    from = star;
                }
            }
            for at in (1..row.len().saturating_sub(1)).rev() {
                if row[at] == "." {
                    row.remove(at);
                }
            }
            if matches!(row.as_slice(), [first, last] if first == "." && matches!(last.as_str(), "." | ""))
            {
                row.pop();
            }
            let mut from = 1;
            while let Some(up) = find(&row, from, "..") {
                from = up + 1;
                if up > 0 && is_name(&row[up - 1]) && row[up - 1] != "**" {
                    let is_in_front_of_star =
                        up == 1 && row.get(2).is_some_and(|next| next == "**");
                    row.drain(up - 1..=up);
                    if is_in_front_of_star {
                        row.insert(0, ".".to_string());
                    } else if row.is_empty() {
                        row.push(String::new());
                    }
                    from = up - 1;
                }
            }
            rows[index] = row;
            index += 1;
        }
        if rows == before {
            return rows;
        }
    }
}

/// `secondPhasePreProcess`, which joins two rows if it finds that one matches more than the other.
/// It can be wrong: `{**/a,a/b}` does not match `a/b`.
fn join_rows(mut rows: Vec<Vec<String>>) -> Vec<Vec<String>> {
    for index in 0..rows.len() {
        let joined = (index + 1..rows.len())
            .find_map(|other| Some((other, join_two_rows(&rows[index], &rows[other])?)));
        if let Some((other, row)) = joined {
            rows[index].clear();
            rows[other] = row;
        }
    }
    rows.retain(|row| !row.is_empty());
    rows
}

/// `partsMatch`
fn join_two_rows(one: &[String], other: &[String]) -> Option<Vec<String>> {
    if one.len() != other.len() {
        return None;
    }
    let is_covered = |name: &str| !name.is_empty() && !name.starts_with('.') && name != "**";
    let (mut a, mut b) = (0, 0);
    let mut joined = vec![];
    // Whether the first row has a `*` for a name of the second one, or the other way round
    let mut is_first_wider = None;
    while let (Some(left), Some(right)) = (one.get(a), other.get(b)) {
        if left == right {
            joined.push(left.clone());
        } else if left == "**" && one.get(a + 1) == Some(right) {
            joined.push(left.clone());
            a += 1;
            continue;
        } else if right == "**" && other.get(b + 1) == Some(left) {
            joined.push(right.clone());
            b += 1;
            continue;
        } else {
            let is_left_wider = left == "*" && is_covered(right);
            let is_right_wider = right == "*" && is_covered(left);
            if !(is_left_wider || is_right_wider)
                || *is_first_wider.get_or_insert(is_left_wider) != is_left_wider
            {
                return None;
            }
            joined.push("*".to_string());
        }
        a += 1;
        b += 1;
    }
    Some(joined)
}

fn parse_segment(segment: &str) -> Part {
    // Both versions read the other wildcards in the same way
    if !segment.contains(['?', '[', '(']) {
        return parse_version_11(segment, IGNORES_CASING);
    }
    let glob: Vec<char> = segment.chars().collect();
    let mut tree = Tree { nodes: vec![], negations: vec![] };
    tree.add(None, None);
    tree.read(&glob, None, 0, 0);
    tree.flatten(ROOT);
    tree.fill_negations();
    let source = tree.source_of(ROOT, false);
    if !source.is_magic {
        // Each character that has a meaning in a regular expression stands behind a `\`
        return Part::Text(source.text.cow_replace('\\', "").into_owned());
    }
    let case = if IGNORES_CASING { "i" } else { "" };
    let unicode = if source.is_unicode { "u" } else { "" };
    let regex = EcmaRegex::new(&format!("^{}$", source.text), &format!("{case}{unicode}"));
    // Node.js throws for a few patterns, such as `[[:alpha:]],`. Such a pattern matches nothing here
    regex.map_or(Part::Text("/".to_string()), |regex| Part::Pattern(regex, source.text))
}

const ROOT: usize = 0;
const NO_DOT: &str = r"(?!\.)";
const NO_UP: &str = r"(?!(?:^|/)\.\.?(?:$|/))";

/// The source of a regular expression for a piece of a segment.
#[derive(Default)]
struct Source {
    text: String,
    /// It has a wildcard.
    is_magic: bool,
    /// It needs the flag `u`.
    is_unicode: bool,
}

#[derive(Clone)]
enum Piece {
    Text(String),
    Node(usize),
}

/// The whole segment, a list such as `!(a|b)`, or one of the choices in a list.
struct Node {
    /// The character in front of a list.
    kind: Option<char>,
    /// The choices of a list, or the pieces of anything else.
    pieces: Vec<Piece>,
    parent: Option<usize>,
    /// How many pieces the parent had before this one. Nothing changes it when pieces move.
    index: usize,
    /// Nothing or another list stands in front of the `)`.
    has_empty_end: bool,
}

/// The class `AST` of `minimatch`.
struct Tree {
    nodes: Vec<Node>,
    negations: Vec<usize>,
}

impl Tree {
    fn add(&mut self, kind: Option<char>, parent: Option<usize>) -> usize {
        let index = parent.map_or(0, |parent| self.nodes[parent].pieces.len());
        self.nodes.push(Node { kind, pieces: vec![], parent, index, has_empty_end: false });
        self.nodes.len() - 1
    }

    fn push_text(&mut self, node: usize, text: String) {
        if !text.is_empty() {
            self.nodes[node].pieces.push(Piece::Text(text));
        }
    }

    /// `parseAST`, which reads the choices of a list up to its `)`, or all of the segment.
    ///
    /// @param `start` - Where the segment starts, or the place of the `(`.
    /// @returns The place behind it.
    fn read(&mut self, glob: &[char], list: Option<usize>, start: usize, depth: usize) -> usize {
        let mut choice = list.map_or(ROOT, |list| self.add(None, Some(list)));
        let mut choices = vec![];
        let mut text = String::new();
        let mut at = start + usize::from(list.is_some());
        while let Some(&char) = glob.get(at) {
            at += 1;
            if char == '[' {
                let end = end_of_class(glob, at);
                text.extend(&glob[at - 1..end]);
                at = end;
                continue;
            }
            if matches!(char, '!' | '?' | '+' | '*' | '@') && glob.get(at) == Some(&'(') {
                let outer = list.and_then(|list| self.nodes[list].kind);
                let is_adopted = outer
                    .is_some_and(|outer| adopts(outer, char) || adopts_with_nothing(outer, char));
                if depth <= 2 || is_adopted {
                    self.push_text(choice, std::mem::take(&mut text));
                    let inner = self.add(Some(char), Some(choice));
                    if char == '!' {
                        self.negations.push(inner);
                    }
                    self.nodes[choice].pieces.push(Piece::Node(inner));
                    at = self.read(glob, Some(inner), at, depth + usize::from(!is_adopted));
                    continue;
                }
            }
            if let Some(list) = list
                && matches!(char, '|' | ')')
            {
                let is_empty = text.is_empty();
                self.push_text(choice, std::mem::take(&mut text));
                choices.push(Piece::Node(choice));
                if char == ')' {
                    self.nodes[list].has_empty_end = is_empty;
                    self.nodes[list].pieces = choices;
                    return at;
                }
                choice = self.add(None, Some(list));
                continue;
            }
            text.push(char);
        }
        if let Some(list) = list {
            // A list without `)` is text
            self.nodes[list].kind = None;
            self.nodes[list].pieces = vec![Piece::Text(glob[start - 1..].iter().collect())];
        } else {
            self.push_text(ROOT, text);
        }
        at
    }

    /// The list that is all that a choice has.
    fn only_list(&self, choice: usize) -> Option<(usize, char)> {
        match (self.nodes[choice].kind, self.nodes[choice].pieces.as_slice()) {
            (None, [Piece::Node(list)]) => Some((*list, self.nodes[*list].kind?)),
            _ => None,
        }
    }

    /// Joins lists that stand alone in a list, such as `+(a|+(b))`.
    fn flatten(&mut self, node: usize) {
        for _ in 0..10 {
            let mut is_done = true;
            let mut at = 0;
            while let Some(piece) = self.nodes[node].pieces.get(at) {
                at += 1;
                let Piece::Node(child) = *piece else { continue };
                self.flatten(child);
                let Some(kind) = self.nodes[node].kind else { continue };
                let Some((list, inner)) = self.only_list(child) else { continue };
                if adopts_with_nothing(kind, inner) {
                    let nothing = self.add(None, Some(list));
                    self.nodes[nothing].pieces.push(Piece::Text(String::new()));
                    self.nodes[list].pieces.push(Piece::Node(nothing));
                }
                let pieces = self.nodes[list].pieces.clone();
                if adopts(kind, inner) || adopts_with_nothing(kind, inner) {
                    self.move_to(node, &pieces);
                    self.nodes[node].pieces.splice(at - 1..at, pieces);
                } else if self.nodes[node].pieces.len() == 1
                    && let Some(joined) = kind_of_both(kind, inner)
                {
                    self.move_to(node, &pieces);
                    self.nodes[node].pieces = pieces;
                    self.nodes[node].kind = Some(joined);
                    self.nodes[node].has_empty_end = false;
                } else {
                    continue;
                }
                is_done = false;
            }
            if is_done {
                return;
            }
        }
    }

    fn move_to(&mut self, parent: usize, pieces: &[Piece]) {
        for piece in pieces {
            if let Piece::Node(node) = piece {
                self.nodes[*node].parent = Some(parent);
            }
        }
    }

    /// `fillNegs`: what stands behind `!(a)` must not follow `a` either, so each choice gets a copy.
    fn fill_negations(&mut self) {
        while let Some(negation) = self.negations.pop() {
            if self.nodes[negation].kind != Some('!') {
                continue;
            }
            let mut node = negation;
            while let Some(parent) = self.nodes[node].parent {
                if self.nodes[parent].kind.is_none() {
                    for at in self.nodes[node].index + 1..self.nodes[parent].pieces.len() {
                        let piece = self.nodes[parent].pieces[at].clone();
                        for choice in self.nodes[negation].pieces.clone() {
                            if let Piece::Node(choice) = choice {
                                self.copy_to(choice, &piece);
                            }
                        }
                    }
                }
                node = parent;
            }
        }
    }

    fn copy_to(&mut self, parent: usize, piece: &Piece) {
        match piece {
            Piece::Text(text) => self.push_text(parent, text.clone()),
            Piece::Node(node) => {
                let copy = self.add(self.nodes[*node].kind, Some(parent));
                for piece in self.nodes[*node].pieces.clone() {
                    self.copy_to(copy, &piece);
                }
                self.nodes[parent].pieces.push(Piece::Node(copy));
            }
        }
    }

    /// Whether a match of the node starts where the name starts.
    fn is_start(&self, node: usize) -> bool {
        let Node { parent, index, .. } = self.nodes[node];
        parent.is_none_or(|parent| {
            let is_negation = |piece: Option<&Piece>| matches!(piece, Some(Piece::Node(before)) if self.nodes[*before].kind == Some('!'));
            self.is_start(parent)
                && (0..index).all(|at| is_negation(self.nodes[parent].pieces.get(at)))
        })
    }

    /// Whether a match of the node ends where the name ends.
    fn is_end(&self, node: usize) -> bool {
        let Node { parent, index, kind, .. } = self.nodes[node];
        parent.is_none_or(|parent| {
            self.nodes[parent].kind == Some('!')
                || (self.is_end(parent)
                    && (kind.is_none() || index + 1 == self.nodes[parent].pieces.len()))
        })
    }

    /// `toRegExpSource`
    ///
    /// @param `dot` - A wildcard matches a dot at the start.
    fn source_of(&self, node: usize, dot: bool) -> Source {
        let Node { ref pieces, kind, parent, .. } = self.nodes[node];
        if let Some(kind) = kind {
            return self.source_of_list(node, kind, dot);
        }
        let (is_start, is_end) = (self.is_start(node), self.is_end(node));
        let is_text = |piece: &Piece| matches!(piece, Piece::Text(_));
        let is_whole = is_start && is_end && pieces.iter().all(is_text);
        let mut source = Source::default();
        for piece in pieces {
            let next = match piece {
                Piece::Text(text) => source_of_text(text, is_whole),
                Piece::Node(list) => self.source_of(*list, dot),
            };
            source.text.push_str(&next.text);
            source.is_magic |= next.is_magic;
            source.is_unicode |= next.is_unicode;
        }
        let is_dots =
            matches!(pieces.as_slice(), [Piece::Text(text)] if matches!(text.as_str(), "." | ".."));
        if is_start && pieces.first().is_some_and(is_text) && !is_dots {
            let starts_with_class = |dots: &str| {
                source.text.strip_prefix(dots).is_some_and(|rest| rest.starts_with('['))
            };
            if (dot && starts_with_class(""))
                || starts_with_class(r"\.")
                || starts_with_class(r"\.\.")
            {
                source.text.insert_str(0, NO_UP);
            } else if !dot && starts_with_class("") {
                source.text.insert_str(0, NO_DOT);
            }
        }
        if parent.is_some_and(|parent| self.nodes[parent].kind == Some('!')) {
            source.text.push_str(r"(?:$|\/)");
        }
        source
    }

    fn source_of_list(&self, node: usize, kind: char, dot: bool) -> Source {
        let Node { ref pieces, has_empty_end, .. } = self.nodes[node];
        let is_start = self.is_start(node);
        let is_whole = is_start && self.is_end(node);
        let no_dot = if is_start && !dot { NO_DOT } else { "" };
        let choices = |dot: bool| {
            let mut all = Source { is_magic: true, ..Source::default() };
            let mut texts = vec![];
            for piece in pieces {
                let Piece::Node(choice) = piece else { continue };
                let source = self.source_of(*choice, dot);
                all.is_unicode |= source.is_unicode;
                if !is_whole || !source.text.is_empty() {
                    texts.push(source.text);
                }
            }
            all.text = texts.join("|");
            all
        };
        let mut source = choices(dot);
        if is_whole && source.text.is_empty() && kind != '!' {
            let text = format!("{kind}({})", "|".repeat(pieces.len() - 1));
            return Source { text, ..Source::default() };
        }
        let body = source.text;
        source.text = if kind == '!' {
            if has_empty_end {
                format!("{no_dot}[^/]+?")
            } else {
                format!("(?:(?!(?:{body})){no_dot}[^/]*?)")
            }
        } else {
            // Only the first of several has to start without a dot
            let later = if matches!(kind, '*' | '+') { choices(true).text } else { String::new() };
            if later.is_empty() || later == body {
                let count = if kind == '@' { String::new() } else { kind.to_string() };
                format!("(?:{body}){count}")
            } else {
                let count = if kind == '*' { "?" } else { "" };
                format!("(?:(?:{body})(?:{later})*?){count}")
            }
        };
        source
    }
}

/// `adoptionMap`: `+(a|@(b))` is `+(a|b)`.
fn adopts(outer: char, inner: char) -> bool {
    matches!(
        (outer, inner),
        ('!' | '?' | '@' | '*' | '+', '@') | ('?' | '*', '?') | ('*', '*') | ('*' | '+', '+')
    )
}

/// `adoptionWithSpaceMap`: `@(a|?(b))` is `@(a|b|)`.
fn adopts_with_nothing(outer: char, inner: char) -> bool {
    matches!((outer, inner), ('!' | '@' | '+', '?') | ('+', '*'))
}

/// `usurpMap`: `?(+(a))` is `*(a)`.
fn kind_of_both(outer: char, inner: char) -> Option<char> {
    match (outer, inner) {
        ('!', '!') => Some('@'),
        ('?', '*' | '+') | ('+', '*' | '?') => Some('*'),
        ('@', inner) => Some(inner),
        _ => None,
    }
}

/// The place of the `]` of a class such as `[a-z]`, or the end of the segment.
///
/// @param `start` - The place behind the `[`.
fn end_of_class(glob: &[char], start: usize) -> usize {
    // A `]` in front stands for itself
    let first = start + usize::from(matches!(glob.get(start), Some('^' | '!'))) + 1;
    (first..glob.len()).find(|&at| glob[at] == ']').unwrap_or(glob.len())
}

/// `parseGlob`
///
/// @param `is_whole` - No list stands around the text or next to it.
fn source_of_text(text: &str, is_whole: bool) -> Source {
    let glob: Vec<char> = text.chars().collect();
    let mut source = Source::default();
    let mut at = 0;
    while let Some(&char) = glob.get(at) {
        at += 1;
        if char == '['
            && let Some((class, end)) = source_of_class(&glob, at)
        {
            source.text.push_str(&class.text);
            source.is_magic |= class.is_magic;
            source.is_unicode |= class.is_unicode;
            at = end;
            continue;
        }
        match char {
            '*' => {
                while glob.get(at) == Some(&'*') {
                    at += 1;
                }
                let is_all = is_whole && glob.iter().all(|char| *char == '*');
                source.text.push_str(if is_all { "[^/]+?" } else { "[^/]*?" });
                source.is_magic = true;
            }
            '?' => {
                source.text.push_str("[^/]");
                source.is_magic = true;
            }
            char => push_literal(&mut source.text, char),
        }
    }
    source
}

/// `regExpEscape`
fn push_literal(source: &mut String, char: char) {
    if "-[]{}()*+?.,\\^$|#".contains(char) || is_whitespace(char) {
        source.push('\\');
    }
    source.push(char);
}

/// Names in a class, their characters, whether these need the flag `u`, and whether the class holds
/// all others in place of these.
const POSIX: [(&str, &str, bool, bool); 14] = [
    ("[:alnum:]", r"\p{L}\p{Nl}\p{Nd}", true, false),
    ("[:alpha:]", r"\p{L}\p{Nl}", true, false),
    ("[:ascii:]", r"\x00-\x7f", false, false),
    ("[:blank:]", r"\p{Zs}\t", true, false),
    ("[:cntrl:]", r"\p{Cc}", true, false),
    ("[:digit:]", r"\p{Nd}", true, false),
    ("[:graph:]", r"\p{Z}\p{C}", true, true),
    ("[:lower:]", r"\p{Ll}", true, false),
    ("[:print:]", r"\p{C}", true, false),
    ("[:punct:]", r"\p{P}", true, false),
    ("[:space:]", r"\p{Z}\t\r\n\v\f", true, false),
    ("[:upper:]", r"\p{Lu}", true, false),
    ("[:word:]", r"\p{L}\p{Nl}\p{Nd}\p{Pc}", true, false),
    ("[:xdigit:]", "A-Fa-f0-9", false, false),
];

/// `parseClass`
///
/// @param `start` - The place behind the `[`.
/// @returns The class and the place behind it, or `None` if the `]` is missing.
fn source_of_class(glob: &[char], start: usize) -> Option<(Source, usize)> {
    let is_negated = matches!(glob.get(start), Some('^' | '!'));
    let first = start + usize::from(is_negated);
    let nothing = || Source { text: "$.".to_string(), is_magic: true, is_unicode: false };
    let mut source = Source { is_magic: true, ..Source::default() };
    let (mut ranges, mut without) = (vec![], String::new());
    let mut range_start: Option<char> = None;
    let mut at = first;
    loop {
        let char = *glob.get(at)?;
        if char == ']' && at > first {
            break;
        }
        let named = POSIX
            .iter()
            .find(|(name, ..)| glob[at..].iter().take(name.len()).copied().eq(name.chars()));
        if let Some((name, characters, is_unicode, is_without)) = named {
            if range_start.is_some() {
                // `[a-[:alpha:]]` has no meaning, and all of the text is gone
                return Some((nothing(), glob.len()));
            }
            if *is_without {
                without.push_str(characters);
            } else {
                ranges.push((*characters).to_string());
            }
            source.is_unicode |= is_unicode;
            at += name.len();
            continue;
        }
        let is_range =
            glob.get(at + 1) == Some(&'-') && glob.get(at + 2).is_some_and(|end| *end != ']');
        if let Some(low) = range_start.take() {
            if char > low {
                ranges.push(format!("{}-{}", escape_in_class(low), escape_in_class(char)));
            } else if char == low {
                ranges.push(escape_in_class(char));
            }
        } else if is_range {
            range_start = Some(char);
            at += 1;
        } else {
            ranges.push(escape_in_class(char));
        }
        at += 1;
    }
    if ranges.is_empty() && without.is_empty() {
        return Some((nothing(), glob.len()));
    }
    let end = at + 1;
    if let ([range], true, false) = (ranges.as_slice(), without.is_empty(), is_negated) {
        // `[a]` is the text `a`
        let mut chars = range.strip_prefix('\\').unwrap_or(range).chars();
        if let (Some(char), None) = (chars.next(), chars.next()) {
            let mut text = String::new();
            push_literal(&mut text, char);
            return Some((Source { text, ..Source::default() }, end));
        }
    }
    let (negation, reverse) = if is_negated { ("^", "") } else { ("", "^") };
    let ranges = ranges.concat();
    source.text = match (ranges.is_empty(), without.is_empty()) {
        (false, false) => format!("([{negation}{ranges}]|[{reverse}{without}])"),
        (false, true) => format!("[{negation}{ranges}]"),
        _ => format!("[{reverse}{without}]"),
    };
    Some((source, end))
}

fn escape_in_class(char: char) -> String {
    if matches!(char, '[' | ']' | '-') { format!("\\{char}") } else { char.to_string() }
}

#[test]
fn test() {
    crate::eslint_parity::port_cases::test("matches_glob");
}
