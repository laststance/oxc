//! Name of a default export, found in the text the way the lexer route of `eslint-plugin-import-x`
//! does it (`deriveDefaultExportSourceName`).
//!
//! That route reads all JavaScript files, and gives up where a parser would still find a name.

use oxc_syntax::identifier::{is_identifier_part, is_identifier_start};

use super::import::is_space;

/// Finds the name in `export default …`, as in `Foo`, `Foo = 1` and `memo(Foo)`.
///
/// @param `text` - The file from `export` on.
pub fn find(text: &str) -> Option<String> {
    // The original cuts the text off, so a longer expression has no name
    let end = text.char_indices().scan(0, |length, (at, char)| {
        *length += char.len_utf16();
        (*length <= 512).then_some(at + char.len_utf8())
    });
    let masked = mask(&text[..end.last().unwrap_or(0)]);
    let rest = masked.trim_start_matches(is_space).strip_prefix("export")?;
    let rest = after_spaces(rest)?.strip_prefix("default")?;
    let mut expression = after_spaces(rest)?;
    // Parentheses and calls around the name that still have to close
    let mut opened = 0;
    let mut is_in_call = false;
    let mut has_call = false;
    for _ in 0..8 {
        if let Some(length) = call_head(expression) {
            expression = &expression[length..];
            opened += 1;
            is_in_call = true;
            has_call = true;
            continue;
        }
        if let Some(inner) = expression.strip_prefix('(') {
            expression = trim_start(inner);
            opened += 1;
            is_in_call = false;
            continue;
        }
        let name = identifier(expression).filter(|name| !KEYWORDS.contains(name))?;
        let mut rest = trim_start(&expression[name.len()..]);
        let is_assignment =
            |rest: &str| rest.starts_with('=') && !rest[1..].starts_with(['=', '>']);
        if opened == 0 {
            return (is_assignment(rest) || is_end(rest)).then(|| name.to_string());
        }
        if rest.starts_with(',') {
            // In plain parentheses this is a list of expressions, which has no name
            rest = is_in_call.then(|| skip_to_close(rest))??;
        }
        if !has_call && is_assignment(rest) {
            let after = skip_assignment(rest, opened)?;
            return is_end(trim_start(after)).then(|| name.to_string());
        }
        for _ in 0..opened {
            rest = trim_start(rest.strip_prefix(')')?);
        }
        if let Some(argument) = rest.strip_prefix('(') {
            // `connect(state)(Component)` has the name in the last call
            expression = trim_start(argument);
            opened = 1;
            is_in_call = true;
            continue;
        }
        return is_end(rest).then(|| name.to_string());
    }
    None
}

/// Words that start an expression without a name.
const KEYWORDS: [&str; 18] = [
    "async",
    "await",
    "class",
    "delete",
    "do",
    "false",
    "function",
    "if",
    "in",
    "instanceof",
    "new",
    "null",
    "switch",
    "this",
    "true",
    "typeof",
    "void",
    "yield",
];

fn trim_start(text: &str) -> &str {
    text.trim_start_matches(is_space)
}

/// The text after at least one space.
fn after_spaces(text: &str) -> Option<&str> {
    let rest = trim_start(text);
    (rest.len() < text.len()).then_some(rest)
}

fn identifier(text: &str) -> Option<&str> {
    let first = text.chars().next().filter(|char| is_identifier_start(*char))?;
    let rest = &text[first.len_utf8()..];
    let end = rest.find(|char| !is_identifier_part(char)).unwrap_or(rest.len());
    Some(&text[..first.len_utf8() + end])
}

/// Length of `memo(` or `React.memo(`.
fn call_head(text: &str) -> Option<usize> {
    let first = identifier(text)?;
    let mut rest = trim_start(&text[first.len()..]);
    let mut is_member = false;
    while let Some(member) = rest.strip_prefix('.') {
        let member = trim_start(member);
        rest = trim_start(&member[identifier(member)?.len()..]);
        is_member = true;
    }
    let rest = trim_start(rest.strip_prefix('(')?);
    (is_member || !KEYWORDS.contains(&first)).then_some(text.len() - rest.len())
}

/// Whether nothing goes on with the expression.
fn is_end(rest: &str) -> bool {
    let is_word = |word: &str| {
        rest.strip_prefix(word).is_some_and(|after| {
            !after.starts_with(|char: char| char.is_ascii_alphanumeric() || char == '_')
        })
    };
    !rest.starts_with([
        '.', '(', '[', '`', '+', '-', '*', '/', '%', '<', '>', '&', '|', '^', '?', ',', ':', '!',
        '~', '=', '\\',
    ]) && !is_word("instanceof")
        && !is_word("in")
}

/// Skips the other arguments of a call.
///
/// @param `text` - It starts at the comma after the first argument.
/// @returns The text from the closing parenthesis on.
fn skip_to_close(text: &str) -> Option<&str> {
    let mut depth = 0;
    for (at, char) in text.char_indices() {
        match char {
            '(' | '[' | '{' => depth += 1,
            ')' if depth == 0 => return Some(&text[at..]),
            ']' | '}' if depth == 0 => return None,
            ')' | ']' | '}' => depth -= 1,
            '`' | '/' | '\'' | '"' => return None,
            _ => {}
        }
    }
    None
}

/// Skips the value of `(Foo = value)` and the parentheses after it.
fn skip_assignment(text: &str, opened: usize) -> Option<&str> {
    let mut depth = 0;
    for (at, char) in text.char_indices() {
        match char {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' if depth > 0 => depth -= 1,
            ')' | ']' | '}' => {
                let mut rest = &text[at + 1..];
                for _ in 1..opened {
                    rest = trim_start(rest).strip_prefix(')')?;
                }
                return Some(rest);
            }
            ',' if depth == 0 => return None,
            '`' | '/' | '\'' | '"' => return None,
            _ => {}
        }
    }
    None
}

/// Replaces texts with zeros and comments with a space.
fn mask(text: &str) -> String {
    let mut masked = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(char) = rest.chars().next() {
        let length = match char {
            '\'' | '"' => text_length(rest, char),
            '/' if rest.starts_with("/*") => rest[2..].find("*/").map(|at| at + 4),
            '/' if rest.starts_with("//") => Some(rest.find(is_line_end).unwrap_or(rest.len())),
            _ => None,
        };
        match length {
            Some(length) if char == '/' => {
                masked.push(' ');
                rest = &rest[length..];
            }
            Some(length) => {
                masked.push_str(&"0".repeat(length));
                rest = &rest[length..];
            }
            None => {
                masked.push(char);
                rest = &rest[char.len_utf8()..];
            }
        }
    }
    masked
}

fn is_line_end(char: char) -> bool {
    matches!(char, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// Length of a text in quotes, or `None` if it does not end on the line.
fn text_length(text: &str, quote: char) -> Option<usize> {
    let mut chars = text.char_indices().skip(1);
    while let Some((at, char)) = chars.next() {
        match char {
            '\n' => return None,
            '\\' => {
                // The original does not know a line break behind a backslash
                chars.next().filter(|(_, char)| !is_line_end(*char))?;
            }
            char if char == quote => return Some(at + 1),
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod test {
    use super::find;

    #[test]
    fn default_export_has_the_name_that_the_lexer_route_finds() {
        for (text, name) in [
            ("export default Foo", Some("Foo")),
            ("export default Foo;", Some("Foo")),
            ("export default Foo = 1", Some("Foo")),
            ("export default (Foo = 1)", Some("Foo")),
            ("export default (Foo)", Some("Foo")),
            ("export default memo(Foo)", Some("Foo")),
            ("export default React.memo(Foo, 'a')", Some("Foo")),
            ("export default connect(state)(Foo)", Some("Foo")),
            // The original gives up on these
            ("export default memo(Foo = 1)", None),
            ("export default connect(() => a)(Foo)", None),
            ("export default Foo == 1", None),
            ("export default Foo instanceof Bar", None),
            ("export default Foo.bar", None),
            ("export default (Foo, Bar)", None),
            ("export default () => {}", None),
            ("export default function () {}", None),
            ("export default 'Foo'", None),
        ] {
            assert_eq!(find(text).as_deref(), name, "{text}");
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::port_cases::test("import_default_name");
}
