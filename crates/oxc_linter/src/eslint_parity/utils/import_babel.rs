//! Reads what only the parser of Babel accepts in a file that the linted file imports.
//!
//! Two things are left of it in real code: `export a from "b"`, a proposal that Babel still reads, and
//! Flow types. TypeScript writes most of those types the same way. The rest gets the words of
//! TypeScript here, and every statement keeps its place, so that rules can look at the text of the file.

use std::borrow::Cow;

use cow_utils::CowUtils;

use oxc_syntax::identifier::{is_identifier_part, is_identifier_start};

use super::{broken_module::after_blanks, import::is_space};

/// Writes a text so that Oxc reads it like Babel. The length and all places stay the same.
///
/// `import_module.rs` calls it for a file that is no plain JavaScript.
pub fn rewrite(text: &str) -> Cow<'_, str> {
    // Oxc refuses a file with this comment as a whole
    let text = text.cow_replace("@flow", "@f_ow");
    let mut bytes = text.as_bytes().to_vec();
    for at in words(&text, "export") {
        rewrite_export(&text, at + "export".len(), &mut bytes);
    }
    for at in words(&text, "import") {
        rewrite_import(&text, at + "import".len(), &mut bytes);
    }
    for at in words(&text, "opaque") {
        rewrite_opaque_type(&text, at, &mut bytes);
    }
    // `{| a: 1 |}` is an object type without other members. No JavaScript has these signs
    for (at, sign) in ["{|", "|}"].iter().flat_map(|signs| text.match_indices(signs)) {
        bytes[at + sign.find('|').unwrap_or_default()] = b' ';
    }
    // Every change wrote one ASCII character over each byte of whole characters
    String::from_utf8(bytes).map_or(text, Cow::Owned)
}

/// Whether the declaration of an `export` is an `opaque type`. The originals do not know that one.
pub fn is_opaque(text: &str, export_start: u32) -> bool {
    text[export_start as usize..].strip_prefix("export").is_some_and(|rest| {
        after_blanks(rest)
            .strip_prefix("opaque")
            .is_some_and(|rest| !rest.starts_with(is_identifier_part))
    })
}

/// Whether a specifier is the `a` of `export a from "b"`, which stands for the default export.
pub fn is_default_from(text: &str, export_start: u32, specifier_start: u32) -> bool {
    let rest = &text[export_start as usize..specifier_start as usize];
    rest.strip_prefix("export").is_some_and(|rest| after_blanks(rest).is_empty())
}

/// Whether a line starts with `export a from "b"`.
///
/// `eslint-plugin-import-x` looks for it in the text, also in comments, before it takes its lexer.
pub fn has_default_from(text: &str) -> bool {
    text.match_indices("export").any(|(at, _)| {
        let before = text[..at].trim_end_matches([' ', '\t']);
        let rest = &text[at + "export".len()..];
        (before.is_empty() || before.ends_with(['\n', '\r', '\u{2028}', '\u{2029}']))
            && rest.starts_with(is_space)
            && name_at(rest.trim_start_matches(is_space)).is_some_and(|name| {
                let rest = &rest.trim_start_matches(is_space)[name.len()..];
                rest.starts_with(is_space)
                    && rest.trim_start_matches(is_space).strip_prefix("from").is_some_and(|rest| {
                        rest.trim_start_matches(is_space).starts_with(['"', '\''])
                    })
            })
    })
}

/// Every place where a word stands alone.
fn words<'t>(text: &'t str, word: &'t str) -> impl Iterator<Item = usize> + 't {
    text.match_indices(word).map(|(at, _)| at).filter(move |&at| {
        let before = text[..at].chars().next_back();
        !before.is_some_and(|char| is_identifier_part(char) || char == '.')
            && !text[at + word.len()..].starts_with(is_identifier_part)
    })
}

/// The name that a text starts with.
fn name_at(text: &str) -> Option<&str> {
    text.starts_with(is_identifier_start)
        .then(|| &text[..text.find(|char| !is_identifier_part(char)).unwrap_or(text.len())])
}

/// Turns `export a from "b"` into `export{a}from "b"`, and `export a, { c } from "b"` into
/// `export{a,  c } from "b"`.
///
/// @param `at` - Place behind the `export`.
fn rewrite_export(text: &str, at: usize, bytes: &mut [u8]) {
    let head = after_blanks(&text[at..]);
    let Some(name) = name_at(head) else { return };
    let start = text.len() - head.len();
    let end = start + name.len();
    let next = after_blanks(&text[end..]);
    if let Some(source) = next.strip_prefix("from") {
        if after_blanks(source).starts_with(['"', '\'']) {
            bytes[at..start].fill(b' ');
            bytes[start - 1] = b'{';
            bytes[end..text.len() - next.len()].fill(b' ');
            bytes[end] = b'}';
        }
    } else if let Some(rest) = next.strip_prefix(',') {
        let rest = after_blanks(rest);
        if rest.starts_with('{') {
            bytes[at..start].fill(b' ');
            bytes[start - 1] = b'{';
            bytes[text.len() - rest.len()] = b' ';
        }
    }
}

/// Turns each `typeof` in front of the name of the module into `type`. To the originals both are types.
fn rewrite_import(text: &str, at: usize, bytes: &mut [u8]) {
    let end = text[at..].find(['"', '\'', '(', ';']).map_or(text.len(), |end| at + end);
    for place in words(&text[at..end], "typeof") {
        bytes[at + place + "type".len()..at + place + "typeof".len()].fill(b' ');
    }
}

/// Turns `opaque type A: B = C` into `type A = C`.
fn rewrite_opaque_type(text: &str, at: usize, bytes: &mut [u8]) {
    let rest = after_blanks(&text[at + "opaque".len()..]);
    let Some(name) = rest.strip_prefix("type").filter(|rest| rest.starts_with(is_space)) else {
        return;
    };
    let name = after_blanks(name);
    let Some(id) = name_at(name) else { return };
    bytes[at..at + "opaque".len()].fill(b' ');
    // The type that everybody may see, which TypeScript has no word for
    let from = text.len() - name.len() + id.len();
    let mut colon = None;
    let mut depth = 0;
    let mut chars = text[from..].char_indices().peekable();
    let mut before = ' ';
    while let Some((index, char)) = chars.next() {
        let is_arrow = char == '=' && chars.peek().is_some_and(|(_, next)| *next == '>');
        match char {
            '(' | '{' | '[' | '<' => depth += 1,
            ')' | '}' | ']' => depth -= 1,
            '>' if before != '=' => depth -= 1,
            ':' if depth == 0 => colon = colon.or(Some(from + index)),
            '=' if depth == 0 && !is_arrow => {
                if let Some(colon) = colon {
                    bytes[colon..from + index].fill(b' ');
                }
                return;
            }
            // `declare opaque type A: B;`, which leaves the word `declare`
            ';' if depth == 0 => {
                bytes[at..from + index].fill(b' ');
                return;
            }
            _ => {}
        }
        before = char;
    }
}

#[test]
fn test() {
    crate::eslint_parity::port_cases::test("import_babel");
}
