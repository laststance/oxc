//! Port of the npm package `is-glob`.

/// Whether a text has the form of a glob pattern.
pub fn is_glob(text: &str) -> bool {
    has_extglob(text) || has_glob_syntax(text.as_bytes())
}

/// Whether the text holds a list such as `@(a|b)` or `!(a)`.
fn has_extglob(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            // An escaped character has no meaning
            b'\\' => index += 2,
            b'@' | b'?' | b'!' | b'+' | b'*' if bytes.get(index + 1) == Some(&b'(') => {
                let line = text[index + 2..].split(['\n', '\r']).next().unwrap_or_default();
                if line.contains(')') {
                    return true;
                }
                index += 1;
            }
            _ => index += 1,
        }
    }
    false
}

fn has_glob_syntax(text: &[u8]) -> bool {
    if text.first() == Some(&b'!') {
        return true;
    }
    let find = |byte: u8, from: usize| -> Option<usize> {
        text.get(from..)?.iter().position(|other| *other == byte).map(|at| at + from)
    };
    // A backslash in front of the closing character turns the whole group into text
    let has_backslash = |from: usize, to: usize| find(b'\\', from).is_some_and(|at| at <= to);
    let mut index = 0;
    while index < text.len() {
        let (byte, next) = (text[index], text.get(index + 1).copied());
        let closes = |open: u8, close: u8| {
            byte == open
                && next != Some(close)
                && find(close, index).is_some_and(|end| end > index && !has_backslash(index, end))
        };
        if byte == b'*'
            || (next == Some(b'?') && matches!(byte, b']' | b'.' | b'+' | b')'))
            || closes(b'[', b']')
            || closes(b'{', b'}')
        {
            return true;
        }
        if byte == b'(' && next == Some(b'?') {
            let kind = text.get(index + 2).copied();
            let is_group = matches!(kind, Some(b':' | b'!' | b'='))
                && text.get(index + 3).is_some_and(|byte| *byte != b')');
            if is_group && find(b')', index).is_some_and(|end| !has_backslash(index, end)) {
                return true;
            }
        }
        if byte == b'('
            && next != Some(b'|')
            && let Some(pipe) = find(b'|', index)
            && text.get(pipe + 1) != Some(&b')')
            && find(b')', pipe).is_some_and(|end| !has_backslash(pipe, end))
        {
            return true;
        }
        if byte == b'\\' {
            index += 2;
            let close = match next {
                Some(b'{') => Some(b'}'),
                Some(b'(') => Some(b')'),
                Some(b'[') => Some(b']'),
                _ => None,
            };
            if let Some(end) = close.and_then(|close| find(close, index)) {
                index = end + 1;
            }
            if text.get(index) == Some(&b'!') {
                return true;
            }
        } else {
            index += 1;
        }
    }
    false
}

#[test]
fn test() {
    crate::eslint_parity::port_cases::test("is_glob");
}
