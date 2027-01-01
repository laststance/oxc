//! Reads what a JavaScript file with a syntax error imports and exports.
//!
//! `eslint-plugin-import-x` reads other files with the npm package `es-module-lexer`, which only looks
//! at `import` and `export`. So it finds the exports of a file with Flow types, or of one that somebody
//! is still writing. Oxc gives no tree for such a file.

use super::import::is_space;

/// Keeps the `import` and `export` statements of a file, and makes the rest blank.
///
/// Values and bodies go as well, so that Oxc can parse the result. Every statement keeps its place.
/// `import_module_info.rs` calls it when Oxc refuses the file.
///
/// @returns `None` for a file that the original does not read this way either, such as one with an open
/// bracket or an `export type`.
pub fn keep_module_statements(text: &str) -> Option<String> {
    let mut reader = Reader {
        text,
        at: 0,
        kept: text
            .bytes()
            .map(|byte| if matches!(byte, b'\n' | b'\r') { byte } else { b' ' })
            .collect(),
        open: vec![],
        before: Before::Start,
        has_statement: false,
        has_meta: false,
        has_outer_meta: false,
        has_nameless: false,
        is_in_value: false,
    };
    while reader.at < text.len() {
        reader.step()?;
    }
    let is_unreadable = ((reader.has_statement || reader.has_meta) && has_other_export(text))
        || (!reader.has_statement && (reader.has_outer_meta || reader.has_nameless));
    if !reader.open.is_empty() || is_unreadable || has_type_export(text) {
        return None;
    }
    String::from_utf8(reader.kept).ok()
}

fn is_word(char: char) -> bool {
    char.is_ascii_alphanumeric() || char == '_'
}

/// Whether the text has `export type` anywhere, which the original leaves to a parser.
pub fn has_type_export(text: &str) -> bool {
    text.match_indices("export").any(|(at, _)| {
        let rest = &text[at + 6..];
        let next = rest.trim_start_matches(is_space);
        let word = &next[..next.find(|char| !is_word(char)).unwrap_or(next.len())];
        !text[..at].ends_with(is_word)
            && next.len() < rest.len()
            && matches!(word, "type" | "typeof")
    })
}

/// Whether a line or a statement starts with `export` and something that the lexer cannot read.
///
/// The original looks at the text alone, so a comment such as `// export it` counts as well.
pub fn has_other_export(text: &str) -> bool {
    text.match_indices("export").any(|(at, _)| {
        let before =
            text[..at].trim_end_matches(|char| is_space(char) && !matches!(char, '\n' | '\r'));
        if !(before.is_empty() || before.ends_with(['\n', '\r', ';', '}', '/'])) {
            return false;
        }
        let rest = &text[at + 6..];
        if rest.starts_with(is_word) {
            return false;
        }
        let head = after_blanks(rest);
        let word = &head[..head.find(|char| !is_word(char)).unwrap_or(head.len())];
        match word {
            "" => !head.starts_with(['{', '*']),
            "async" => !head[5..].trim_start_matches(is_space).starts_with("function"),
            "const" => {
                let next = after_blanks(&head[5..]).strip_prefix("enum");
                next.is_some_and(|rest| !rest.starts_with(is_word))
            }
            word => !matches!(word, "default" | "function" | "class" | "let" | "var"),
        }
    })
}

/// The text behind spaces and comments.
pub fn after_blanks(text: &str) -> &str {
    let mut rest = text;
    loop {
        rest = rest.trim_start_matches(is_space);
        rest = if let Some((_, after)) =
            rest.strip_prefix("/*").and_then(|comment| comment.split_once("*/"))
        {
            after
        } else if rest.starts_with("//") {
            &rest[rest.find(['\n', '\r']).unwrap_or(rest.len())..]
        } else {
            return rest;
        };
    }
}

/// What stands in front of a character. It decides whether `/` starts a regular expression.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Before {
    Start,
    /// A name, a number, a text or `]`
    Value,
    /// `)`, and whether it closes `if (…)` or a loop
    Parenthesis(bool),
    /// `.`, after which a word is only a name
    Dot,
    /// An operator, a keyword such as `return`, or an opening bracket
    Operator,
}

struct Reader<'t> {
    text: &'t str,
    at: usize,
    kept: Vec<u8>,
    /// Open brackets, each with whether it belongs to `if` or a loop. A template has a backtick.
    open: Vec<(u8, bool)>,
    before: Before,
    /// Whether there is any `import` or `export`.
    has_statement: bool,
    /// Whether there is an `import.meta`.
    has_meta: bool,
    /// Whether one stands outside of brackets, where the lexer for CommonJS refuses it.
    has_outer_meta: bool,
    /// Whether there is an `export const = 1`.
    has_nameless: bool,
    /// Whether an `import()` belongs to the value of the statement that was kept last.
    is_in_value: bool,
}

const KEYWORDS_BEFORE_VALUES: [&str; 17] = [
    "return",
    "typeof",
    "case",
    "do",
    "else",
    "in",
    "instanceof",
    "new",
    "delete",
    "void",
    "throw",
    "yield",
    "await",
    "of",
    "default",
    "extends",
    "export",
];

impl<'t> Reader<'t> {
    fn rest(&self) -> &'t str {
        &self.text[self.at..]
    }

    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    /// Goes over one token.
    fn step(&mut self) -> Option<()> {
        self.skip_blanks()?;
        let Some(byte) = self.peek() else { return Some(()) };
        match byte {
            b'\'' | b'"' => self.skip_text()?,
            b'`' => {
                self.at += 1;
                self.template()?;
            }
            b'/' if self.starts_pattern() => self.skip_pattern()?,
            b'(' | b'[' | b'{' => {
                let is_condition = byte == b'(' && self.follows_condition();
                self.open.push((byte, is_condition));
                self.at += 1;
                self.before = Before::Operator;
            }
            b')' | b']' | b'}' => {
                // The lexer only counts brackets
                let (open, is_condition) = self.open.pop()?;
                self.at += 1;
                if open == b'`' {
                    // The end of `${…}`
                    return self.template();
                }
                self.before = match byte {
                    b')' => Before::Parenthesis(is_condition),
                    b']' => Before::Value,
                    _ => Before::Start,
                };
            }
            b';' if self.open.is_empty() => {
                // Two statements can share a line
                self.write(self.at, ";");
                self.at += 1;
                self.before = Before::Start;
                self.is_in_value = false;
            }
            _ if self.word().is_empty() => {
                self.at += self.rest().chars().next()?.len_utf8();
                self.before = if byte == b'.' { Before::Dot } else { Before::Operator };
            }
            _ => self.step_word()?,
        }
        Some(())
    }

    fn step_word(&mut self) -> Option<()> {
        let (start, word) = (self.at, self.word());
        let is_name = self.before == Before::Dot;
        self.at += word.len();
        self.before =
            if KEYWORDS_BEFORE_VALUES.contains(&word) { Before::Operator } else { Before::Value };
        match word {
            _ if is_name => {}
            "import" => self.import(start)?,
            "export" if self.open.is_empty() => self.export(start)?,
            _ => {}
        }
        Some(())
    }

    fn import(&mut self, start: usize) -> Option<()> {
        self.skip_blanks()?;
        match self.peek()? {
            b'(' => {
                self.has_statement = true;
                // Only a text says which file it loads
                let open = self.at;
                self.open.push((b'(', false));
                self.at += 1;
                self.before = Before::Operator;
                self.skip_blanks()?;
                let source = self.at;
                if !matches!(self.peek(), Some(b'\'' | b'"')) {
                    return Some(());
                }
                self.skip_text()?;
                let end = self.at;
                self.skip_blanks()?;
                if matches!(self.peek(), Some(b')' | b',')) {
                    self.keep(start, start + 6);
                    self.keep(open, open + 1);
                    self.keep(source, end);
                    self.write(end, ")");
                    // Several of them can be in one value, or in one line
                    match start.checked_sub(1).map(|at| (at, self.kept[at])) {
                        Some((at, b' ' | b'0')) if self.is_in_value => self.write(at, "+"),
                        Some((at, b' ')) => self.write(at, ";"),
                        _ => {}
                    }
                }
                Some(())
            }
            b'.' => {
                self.has_meta = true;
                self.has_outer_meta |= self.open.is_empty();
                Some(())
            }
            _ if !self.open.is_empty() => Some(()),
            _ => self.keep_to_source(start),
        }
    }

    /// Keeps a statement up to the path that it ends with.
    fn keep_to_source(&mut self, start: usize) -> Option<()> {
        loop {
            self.skip_blanks()?;
            match self.peek()? {
                b'\'' | b'"' => {
                    let is_name = self.text[start..self.at].contains('{')
                        && !self.text[start..self.at].contains('}');
                    self.skip_text()?;
                    if !is_name {
                        self.keep(start, self.at);
                        return Some(());
                    }
                }
                b'{' | b'}' | b',' | b'*' => self.at += 1,
                _ => {
                    let word = self.word();
                    if word.is_empty() && self.text[start..].starts_with("import") {
                        // Without braces, the lexer takes the next text for the path, wherever it stands
                        if self.text[start..self.at].contains('{') {
                            return None;
                        }
                        self.at += self.rest().find(['\'', '"'])?;
                        let path = self.at;
                        self.skip_text()?;
                        self.keep(path, self.at);
                        // A name right behind `import` is the default import
                        let words = self.text[start + 6..path].trim_start_matches(is_space);
                        let name = path - words.len();
                        let end = name + words.find(|char| !is_word(char)).unwrap_or_default();
                        if name < end && end + 5 <= path {
                            self.keep(start, end);
                            self.write(end, " from");
                        } else {
                            self.keep(start, start + 6);
                        }
                        return Some(());
                    }
                    if word.is_empty() {
                        return Some(());
                    }
                    // The original leaves imports of types to a parser
                    if matches!(word, "type" | "typeof") {
                        return None;
                    }
                    self.at += word.len();
                }
            }
        }
    }

    fn export(&mut self, start: usize) -> Option<()> {
        self.skip_blanks()?;
        let word = self.word();
        match word {
            "" => match self.peek()? {
                b'*' => self.keep_to_source(start)?,
                b'{' => {
                    let list = self.at;
                    self.skip_group()?;
                    let end = self.at;
                    self.skip_blanks()?;
                    if self.word() == "from" {
                        self.at = list;
                        self.keep_to_source(start)?;
                    } else {
                        self.at = end;
                        self.keep(start, end);
                    }
                }
                _ => return None,
            },
            "default" => {
                self.at += word.len();
                let end = self.at;
                self.skip_blanks()?;
                // `export default from "a"` is no JavaScript, and the lexer loses the path. The original
                // only looks for it at the start of a line
                let line = self.text[..start].trim_end_matches([' ', '\t']);
                let is_line_start = line.is_empty() || line.ends_with(['\n', '\r']);
                if self.word() == "from" && is_line_start {
                    let next = self.rest()[4..].trim_start_matches(is_space);
                    if next.starts_with(['\'', '"']) {
                        return None;
                    }
                }
                if !self.keep_head(start) {
                    self.keep(start, end);
                    // One character for a value that nobody asks for
                    self.write(end + 1, "0");
                    self.is_in_value = true;
                }
            }
            "const" | "let" | "var" => {
                let end = self.at;
                self.at += word.len();
                self.skip_blanks()?;
                if self.word() == "enum" {
                    return None;
                }
                // `export const = 1` has no name to export
                if self.word().is_empty() && !matches!(self.peek(), Some(b'{' | b'[')) {
                    self.has_nameless = true;
                    return Some(());
                }
                self.keep(start, end);
                self.write(end, "var");
                self.declarators()?;
            }
            // The original leaves `export enum` and the like to a parser
            _ if !self.keep_head(start) => return None,
            _ => {}
        }
        Some(())
    }

    /// Keeps `function a` or `class A`, with an empty body.
    fn keep_head(&mut self, start: usize) -> bool {
        let at = self.at;
        let is_async = self.word() == "async";
        if is_async {
            self.at += 5;
            let _ = self.skip_blanks();
        }
        let word = self.word();
        let body = match word {
            "function" => "(){}",
            "class" if !is_async => "{}",
            _ => {
                self.at = at;
                return false;
            }
        };
        self.at += word.len();
        let _ = self.skip_blanks();
        if word == "function" && self.peek() == Some(b'*') {
            self.at += 1;
            let _ = self.skip_blanks();
        }
        let name = self.word();
        if !matches!(name, "extends") {
            self.at += name.len();
        }
        self.keep(start, self.at);
        self.write(self.at, body);
        true
    }

    /// Keeps the names in `const a = 1, { b } = c`.
    fn declarators(&mut self) -> Option<()> {
        let mut comma: Option<usize> = None;
        let mut has_name = false;
        loop {
            self.skip_blanks()?;
            let start = self.at;
            // Only a pattern has to have a value
            let mut value = None;
            let mut is_kept = true;
            if matches!(self.peek(), Some(b'{' | b'[')) {
                self.skip_group()?;
                self.keep(start, self.at);
                value = Some(self.at);
            } else {
                let name = self.word();
                if name.is_empty() {
                    return Some(());
                }
                self.at += name.len();
                let end = self.at;
                self.skip_blanks()?;
                let is_next_line = self.text[end..self.at].contains(['\n', '\r']);
                let is_whole = is_next_line
                    || matches!(self.peek(), None | Some(b'=' | b',' | b':' | b';' | b'}'));
                // The lexer always has the first name, and the others only if a value can follow
                is_kept = is_whole || !has_name;
                if is_kept {
                    self.keep(start, end);
                }
                if !is_whole && !has_name {
                    self.write_value(Some(end));
                    self.is_in_value = true;
                    return Some(());
                }
                self.at = end;
            }
            has_name = true;
            if is_kept && let Some(comma) = comma {
                self.keep(comma, comma + 1);
            }
            // The value ends at a comma or a semicolon, or where a line starts another statement
            let depth = self.open.len();
            self.before = Before::Value;
            self.is_in_value = true;
            let mut has_value = !is_kept;
            loop {
                let end = self.at;
                self.skip_blanks()?;
                let is_new_line = self.text[end..self.at].contains(['\n', '\r']);
                let is_done = self.before != Before::Operator && self.before != Before::Dot;
                match self.peek() {
                    None | Some(b';' | b'}' | b')' | b']') if self.open.len() == depth => {
                        self.is_in_value = false;
                        self.write_value(value);
                        return Some(());
                    }
                    Some(b'=') if self.open.len() == depth && !has_value => {
                        has_value = true;
                        value = Some(self.at);
                        self.write_value(value.take());
                    }
                    Some(b',') if self.open.len() == depth => {
                        self.write_value(value);
                        comma = Some(self.at);
                        self.at += 1;
                        break;
                    }
                    Some(_)
                        if self.open.len() == depth
                            && is_new_line
                            && (is_done || self.word() == "export")
                            && !self.word().is_empty() =>
                    {
                        self.is_in_value = false;
                        self.write_value(value);
                        return Some(());
                    }
                    None => return None,
                    Some(_) => self.step()?,
                }
            }
        }
    }

    fn write_value(&mut self, at: Option<usize>) {
        if let Some(at) = at {
            self.write(at, "=0");
        }
    }

    /// Goes from an opening bracket to behind the one that closes it.
    fn skip_group(&mut self) -> Option<()> {
        let depth = self.open.len();
        self.step()?;
        while self.open.len() > depth {
            self.peek()?;
            self.step()?;
        }
        Some(())
    }

    fn keep(&mut self, start: usize, end: usize) {
        self.has_statement = true;
        self.kept[start..end].copy_from_slice(&self.text.as_bytes()[start..end]);
    }

    /// Writes something short over what is there. A file can end in the middle of it.
    fn write(&mut self, at: usize, text: &str) {
        for (index, byte) in text.bytes().enumerate() {
            match self.kept.get_mut(at + index) {
                Some(place) => *place = byte,
                None => self.kept.push(byte),
            }
        }
    }

    fn word(&self) -> &'t str {
        let rest = self.rest();
        let is_part = |char: char| char.is_alphanumeric() || matches!(char, '$' | '_' | '\\' | '#');
        &rest[..rest.find(|char| !is_part(char)).unwrap_or(rest.len())]
    }

    /// Whether the `(` at this place belongs to `if`, `while` or `for`.
    fn follows_condition(&self) -> bool {
        let before = self.text[..self.at].trim_end_matches(is_space);
        ["if", "while", "for", "await"].iter().any(|word| {
            before.strip_suffix(word).is_some_and(|before| {
                !before.ends_with(|char: char| {
                    char.is_alphanumeric() || matches!(char, '$' | '_' | '.')
                })
            })
        })
    }

    fn skip_blanks(&mut self) -> Option<()> {
        loop {
            let rest = self.rest();
            if rest.starts_with("//") {
                self.at += rest.find(['\n', '\r']).unwrap_or(rest.len());
            } else if let Some(comment) = rest.strip_prefix("/*") {
                self.at += "/*".len() + comment.find("*/")? + "*/".len();
            } else {
                let blanks = rest.len() - rest.trim_start_matches(is_space).len();
                if blanks == 0 {
                    return Some(());
                }
                self.at += blanks;
            }
        }
    }

    fn skip_text(&mut self) -> Option<()> {
        let quote = self.peek()?;
        self.at += 1;
        loop {
            match self.peek()? {
                b'\\' => self.at += 2,
                b'\n' | b'\r' => return None,
                byte => {
                    self.at += 1;
                    if byte == quote {
                        break;
                    }
                }
            }
        }
        self.before = Before::Value;
        Some(())
    }

    /// Goes on in a template up to its end, or to behind `${`.
    fn template(&mut self) -> Option<()> {
        let bytes = self.text.as_bytes();
        loop {
            match self.peek()? {
                b'\\' => self.at += 2,
                b'`' => {
                    self.at += 1;
                    self.before = Before::Value;
                    return Some(());
                }
                b'$' if bytes.get(self.at + 1) == Some(&b'{') => {
                    self.at += 2;
                    self.open.push((b'`', false));
                    self.before = Before::Operator;
                    return Some(());
                }
                _ => self.at += 1,
            }
        }
    }

    fn starts_pattern(&self) -> bool {
        match self.before {
            Before::Start | Before::Operator | Before::Parenthesis(true) => true,
            Before::Value | Before::Dot | Before::Parenthesis(false) => false,
        }
    }

    fn skip_pattern(&mut self) -> Option<()> {
        self.at += 1;
        let mut is_in_class = false;
        loop {
            match self.peek()? {
                b'\\' => self.at += 2,
                b'\n' | b'\r' => return None,
                byte => {
                    self.at += 1;
                    match byte {
                        b'[' => is_in_class = true,
                        b']' => is_in_class = false,
                        b'/' if !is_in_class => break,
                        _ => {}
                    }
                }
            }
        }
        self.at += self.word().len();
        self.before = Before::Value;
        Some(())
    }
}

#[test]
fn test() {
    crate::eslint_parity::port_cases::test("broken_module");
}
