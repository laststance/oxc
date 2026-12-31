//! The text of the error that `JSON.parse` throws in Node.js.
//!
//! Some rules put it in their message, so `serde_json`, which words it in another way, is no help.

/// Finds the first mistake in a text that is not valid JSON.
///
/// @returns `None` if the text is valid.
pub fn describe_json_error(text: &str) -> Option<String> {
    let mut parser = Parser { units: text.encode_utf16().collect(), at: 0 };
    let error = parser.document().err()?;
    Some(parser.describe(&error))
}

struct Parser {
    /// JavaScript counts an emoji as two.
    units: Vec<u16>,
    at: usize,
}

enum Error {
    /// A character that fits nowhere, at the current place.
    Unexpected,
    /// A known mistake with its position.
    At(&'static str, usize),
}

type Result = std::result::Result<(), Error>;

impl Parser {
    /// The next unit. Half an emoji fits nowhere but in a string, like any other character above U+00FF.
    fn peek(&self) -> Option<char> {
        let unit = u32::from(*self.units.get(self.at)?);
        Some(char::from_u32(unit).unwrap_or(char::REPLACEMENT_CHARACTER))
    }

    fn skip_space(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t' | '\n' | '\r')) {
            self.at += 1;
        }
    }

    fn document(&mut self) -> Result {
        self.value()?;
        self.skip_space();
        if self.peek().is_some() {
            return Err(Error::At("Unexpected non-whitespace character after JSON", self.at));
        }
        Ok(())
    }

    fn value(&mut self) -> Result {
        self.skip_space();
        match self.peek() {
            Some('"') => self.string(),
            Some('{') => self.object(),
            Some('[') => self.array(),
            Some('-' | '0'..='9') => self.number(),
            Some('t') => self.word("true"),
            Some('f') => self.word("false"),
            Some('n') => self.word("null"),
            _ => Err(Error::Unexpected),
        }
    }

    fn word(&mut self, word: &str) -> Result {
        for char in word.chars() {
            if self.peek() != Some(char) {
                return Err(Error::Unexpected);
            }
            self.at += 1;
        }
        Ok(())
    }

    fn object(&mut self) -> Result {
        self.at += 1;
        self.skip_space();
        if self.peek() == Some('}') {
            self.at += 1;
            return Ok(());
        }
        let mut problem = "Expected property name or '}'";
        loop {
            self.skip_space();
            if self.peek() != Some('"') {
                return Err(Error::At(problem, self.at));
            }
            self.string()?;
            self.skip_space();
            if self.peek() != Some(':') {
                return Err(Error::At("Expected ':' after property name", self.at));
            }
            self.at += 1;
            self.value()?;
            self.skip_space();
            match self.peek() {
                Some(',') => self.at += 1,
                Some('}') => {
                    self.at += 1;
                    return Ok(());
                }
                _ => return Err(Error::At("Expected ',' or '}' after property value", self.at)),
            }
            problem = "Expected double-quoted property name";
        }
    }

    fn array(&mut self) -> Result {
        self.at += 1;
        self.skip_space();
        if self.peek() == Some(']') {
            self.at += 1;
            return Ok(());
        }
        loop {
            self.value()?;
            self.skip_space();
            match self.peek() {
                Some(',') => self.at += 1,
                Some(']') => {
                    self.at += 1;
                    return Ok(());
                }
                _ => return Err(Error::At("Expected ',' or ']' after array element", self.at)),
            }
        }
    }

    fn string(&mut self) -> Result {
        self.at += 1;
        loop {
            match self.peek() {
                None => return Err(Error::At("Unterminated string", self.at)),
                Some('"') => {
                    self.at += 1;
                    return Ok(());
                }
                Some('\\') => {
                    self.at += 1;
                    match self.peek() {
                        Some('"' | '\\' | '/' | 'b' | 'f' | 'n' | 'r' | 't') => self.at += 1,
                        Some('u') => {
                            self.at += 1;
                            for _ in 0..4 {
                                if !self.peek().is_some_and(|char| char.is_ascii_hexdigit()) {
                                    return Err(Error::At("Bad Unicode escape", self.at));
                                }
                                self.at += 1;
                            }
                        }
                        Some('\0'..='\u{ff}') => {
                            return Err(Error::At("Bad escaped character", self.at));
                        }
                        _ => return Err(Error::Unexpected),
                    }
                }
                Some(char) if char < ' ' => {
                    return Err(Error::At("Bad control character in string literal", self.at));
                }
                Some(_) => self.at += 1,
            }
        }
    }

    fn digits(&mut self, problem: &'static str) -> Result {
        if !self.peek().is_some_and(|char| char.is_ascii_digit()) {
            return Err(Error::At(problem, self.at));
        }
        while self.peek().is_some_and(|char| char.is_ascii_digit()) {
            self.at += 1;
        }
        Ok(())
    }

    fn number(&mut self) -> Result {
        if self.peek() == Some('-') {
            self.at += 1;
        }
        if self.peek() == Some('0') {
            self.at += 1;
            // `01` is two numbers in a row
            if self.peek().is_some_and(|char| char.is_ascii_digit()) {
                return Err(Error::At("Unexpected number", self.at));
            }
        } else {
            self.digits("No number after minus sign")?;
        }
        if self.peek() == Some('.') {
            self.at += 1;
            self.digits("Unterminated fractional number")?;
        }
        if matches!(self.peek(), Some('e' | 'E')) {
            self.at += 1;
            if matches!(self.peek(), Some('+' | '-')) {
                self.at += 1;
            }
            self.digits("Exponent part is missing a number")?;
        }
        Ok(())
    }

    /// A part of the text. It can start or end with half an emoji, which a message writes as a number.
    fn text(&self, from: usize, to: usize) -> String {
        char::decode_utf16(self.units[from..to].iter().copied())
            .map(|char| {
                char.map_or_else(|half| format!("\\u{:x}", half.unpaired_surrogate()), String::from)
            })
            .collect()
    }

    fn describe(&self, error: &Error) -> String {
        let length = self.units.len();
        match error {
            Error::At(problem, at) => {
                let is = |index: usize, char: u8| self.units.get(index) == Some(&u16::from(char));
                let breaks: Vec<usize> = (0..*at)
                    .filter(|index| {
                        is(*index, b'\n')
                            || (is(*index, b'\r') && !(index + 1 < *at && is(index + 1, b'\n')))
                    })
                    .collect();
                let line_start = breaks.last().map_or(0, |index| index + 1);
                let place = if problem.ends_with("JSON") { "" } else { " in JSON" };
                format!(
                    "{problem}{place} at position {at} (line {} column {})",
                    breaks.len() + 1,
                    at - line_start + 1
                )
            }
            Error::Unexpected => {
                let Some(token) = self.peek() else {
                    return "Unexpected end of JSON input".to_string();
                };
                if token == '"' {
                    return self.describe(&Error::At("Unexpected string", self.at));
                }
                if token.is_ascii_digit() || token == '-' {
                    return self.describe(&Error::At("Unexpected number", self.at));
                }
                let all = self.text(0, length);
                if matches!(all.as_str(), "NaN" | "Infinity" | "undefined" | "[object Object]") {
                    return format!("\"{all}\" is not valid JSON");
                }
                // Long texts show ten characters on each side
                let (start, end) = (self.at.saturating_sub(10), (self.at + 10).min(length));
                let around = if length < 21 {
                    format!("\"{all}\"")
                } else if self.at < 10 {
                    format!("\"{}\"...", self.text(0, end))
                } else if self.at >= length - 10 {
                    format!("...\"{}\"", self.text(start, length))
                } else {
                    format!("...\"{}\"...", self.text(start, end))
                };
                let token = self.text(self.at, self.at + 1);
                format!("Unexpected token '{token}', {around} is not valid JSON")
            }
        }
    }
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn errors_read_like_those_of_node() {
        let cases = [
            ("", "Unexpected end of JSON input"),
            ("{", "Expected property name or '}' in JSON at position 1 (line 1 column 2)"),
            (
                "{\n  \"a\": 1,\n}",
                "Expected double-quoted property name in JSON at position 12 (line 3 column 1)",
            ),
            (
                "{\"a\" 1}",
                "Expected ':' after property name in JSON at position 5 (line 1 column 6)",
            ),
            (
                "{\"a\": 1 \"b\"}",
                "Expected ',' or '}' after property value in JSON at position 8 (line 1 column 9)",
            ),
            (
                "[1 2]",
                "Expected ',' or ']' after array element in JSON at position 3 (line 1 column 4)",
            ),
            ("\"a", "Unterminated string in JSON at position 2 (line 1 column 3)"),
            ("nope", "Unexpected token 'o', \"nope\" is not valid JSON"),
            (
                "{\"name\": wrong, \"version\": 1}",
                "Unexpected token 'w', \"{\"name\": wrong, \"ve\"... is not valid JSON",
            ),
            (
                "{} x",
                "Unexpected non-whitespace character after JSON at position 3 (line 1 column 4)",
            ),
        ];
        for (text, error) in cases {
            assert_eq!(describe_json_error(text).as_deref(), Some(error), "{text}");
        }
        assert_eq!(describe_json_error("{\"a\": [1, -2.5e3, true, null]}"), None);
    }
}

#[test]
fn test() {
    crate::eslint_parity::port_cases::test("json_error");
}
