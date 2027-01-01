//! Port of the npm package `picomatch` 2, as `micromatch` 4 runs it for the `overrides` of Prettier.
//!
//! It turns a glob into the source of a regular expression, as the original does, which also gives
//! broken globs the meaning that they have there. The source leaves out what only a path with a part
//! `.` or `..`, a slash at either end or a line break shows, because no file that is linted has one.
//! The original also has short ways for common globs. Only the one for `**.js` matches other files.

use super::{
    ecma_regex::EcmaRegex,
    js_text::{js_trim, unit_chars},
    node_path,
};

/// Any part of a path, which is what `*` stands for.
const STAR: &str = "[^/]*?";
/// Any number of folders, which is what `**` stands for.
///
/// The original can escape a parenthesis in it, or cut it off in the middle, if the glob is broken.
const GLOBSTAR: &str = r"(?:(?:(?!(?:^|\/)\.{1,2}(?:\/|$)).)*?)";

/// A glob that is ready to match paths.
#[derive(Debug)]
pub struct Picomatch {
    glob: String,
    is_negated: bool,
    /// `None` if the source is not a valid regular expression. The glob then matches nothing.
    regex: Option<EcmaRegex>,
}

impl Picomatch {
    /// `picomatch(glob, { dot: true })`
    ///
    /// # Returns
    /// `None` if the original throws.
    pub fn new(glob: &str) -> Option<Self> {
        if glob.is_empty() {
            return None;
        }
        let name = glob.strip_prefix("./").unwrap_or(glob);
        let input = unit_chars(name);
        // `**.js` also matches files in folders, other than `**a.js`
        let is_anywhere = name.strip_prefix("**.").is_some_and(|ends| {
            ends.split('.').all(|end| !end.is_empty() && end.chars().all(is_word))
        });
        let is_plain = !matches!(*input, ['*' | '!', ..])
            && !input.iter().any(|char| r#"/()[]{}""#.contains(*char));
        let (is_negated, source) = if is_anywhere {
            (false, format!("{GLOBSTAR}{}", escape_regex(&name[2..])))
        } else if is_plain {
            (false, plain_source(&input))
        } else {
            glob_source(&input)?
        };
        let regex = EcmaRegex::new(&format!("^(?:{source})$"), "").ok();
        Some(Self { glob: glob.to_string(), is_negated, regex })
    }

    /// @param `path` - Of a file, relative to a folder above it.
    /// @param `by_name` - The option `basename`, with which the folders do not count.
    pub fn is_match(&self, path: &str, by_name: bool) -> bool {
        let text = if by_name { node_path::basename(path) } else { path };
        path == self.glob
            || self.regex.as_ref().is_some_and(|regex| regex.is_match(text) != self.is_negated)
    }
}

/// The source for a glob without groups, folders and quotes, where `|` has no meaning.
fn plain_source(input: &[char]) -> String {
    let mut source = String::new();
    let mut rest = input;
    while let [first, after @ ..] = rest {
        rest = after;
        if is_word(*first) {
            source.push(*first);
            continue;
        }
        let mut sign = *first;
        let is_escaped = sign == '\\' && after.first().is_some_and(|next| !is_word(*next));
        if is_escaped {
            sign = after[0];
            rest = &after[1..];
        }
        let more = rest.iter().take_while(|char| **char == sign).count();
        rest = &rest[more..];
        match (sign, is_escaped) {
            ('.', _) => source += &r"\.".repeat(more + 1),
            ('?', false) => source += &"[^/]".repeat(more + 1),
            ('?', true) => {
                source += r"\?";
                source += &"[^/]".repeat(more);
            }
            ('*', false) => source += STAR,
            ('*', true) => source += if more > 0 { r"\*[^/]*?" } else { r"\*" },
            ('\\', false) => source.push('\\'),
            _ => {
                source.push('\\');
                source.extend(std::iter::repeat_n(sign, more + 1));
            }
        }
    }
    // One backslash of an odd number stays, and two of an even one
    let mut joined = String::with_capacity(source.len());
    let mut rest = &*source;
    while let Some(at) = rest.find('\\') {
        let (before, slashes) = rest.split_at(at);
        let count = slashes.bytes().take_while(|byte| *byte == b'\\').count();
        joined += before;
        joined += if count % 2 == 0 { r"\\" } else { r"\" };
        rest = &slashes[count..];
    }
    joined + rest
}

fn is_word(char: char) -> bool {
    char.is_ascii_alphanumeric() || char == '_'
}

/// The source for a glob, and whether an odd number of `!` negates it.
fn glob_source(input: &[char]) -> Option<(bool, String)> {
    let mut negations = 0;
    if input[0] == '!' && !opens_group(&input[1..]) {
        negations = 1;
        while let ['!', after @ ..] = &input[negations..]
            && (after.first() != Some(&'(') || after.get(1) == Some(&'?'))
        {
            negations += 1;
        }
    }
    let mut rest = &input[negations..];
    // The original counts one `!` too few here if their number is even
    if negations == 0 || negations % 2 == 1 {
        while let ['.', '/', after @ ..] = rest {
            rest = after;
        }
    }
    Some((negations % 2 == 1, Parser::new(rest).parse()?))
}

/// Whether `!` in front of this starts a group. `!(?=a)` and the like do not.
fn opens_group(after: &[char]) -> bool {
    after.first() == Some(&'(') && !matches!(after, [_, '?', '!' | '=' | '<' | ':', ..])
}

/// `utils.escapeRegex(text)`
fn escape_regex(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for char in text.chars() {
        if is_regex_char(char) {
            escaped.push('\\');
        }
        escaped.push(char);
    }
    escaped
}

fn is_regex_char(char: char) -> bool {
    "-*+?.^${}(|)[]".contains(char)
}

fn posix_class(name: &str) -> Option<&'static str> {
    Some(match name {
        "alnum" => "a-zA-Z0-9",
        "alpha" => "a-zA-Z",
        "ascii" => r"\x00-\x7F",
        "blank" => r" \t",
        "cntrl" => r"\x00-\x1F\x7F",
        "digit" => "0-9",
        "graph" => r"\x21-\x7E",
        "lower" => "a-z",
        "print" => r"\x20-\x7E ",
        "punct" => r##"\-!"#$%&'()\*+,./:;<=>?@[\]^_`{|}~"##,
        "space" => r" \t\r\n\v\f",
        "upper" => "A-Z",
        "word" => "A-Za-z0-9_",
        "xdigit" => "A-Fa-f0-9",
        _ => return None,
    })
}

/// The source for a group with `+` or `*` that the original does not repeat, because a regular
/// expression could take forever with it. Port of `analyzeRepeatedExtglob`.
///
/// @param `group` - With its sign and parentheses.
fn replace_slow_group(group: &str) -> Option<String> {
    let branches = split_branches(&group[2..group.len() - 1]);
    let is_wildcard = |branch: &&str| branch.chars().all(|char| matches!(char, '*' | '?'));
    if branches.len() > 1 && (branches.iter().any(is_wildcard) || repeat_same_char(&branches)) {
        return Some(escape_regex(group));
    }
    branches.iter().find_map(|branch| {
        repeated_chars(branch)
            .or_else(|| (repeated_group(branch)?.1.is_empty()).then(|| escape_regex(group)))
    })
}

/// Splits at each `|` that is not in brackets, parentheses or quotes.
fn split_branches(body: &str) -> Vec<&str> {
    let mut nesting = Nesting::default();
    let is_separator = |char: char| nesting.is_outside(char) && char == '|';
    body.split(is_separator).map(js_trim).collect()
}

/// Follows brackets, parentheses, quotes and backslashes.
#[derive(Default)]
struct Nesting {
    is_escaped: bool,
    is_in_quotes: bool,
    brackets: usize,
    parens: usize,
}

impl Nesting {
    /// Goes on by one character.
    ///
    /// @returns Whether nothing is open after it.
    fn is_outside(&mut self, char: char) -> bool {
        if self.is_escaped {
            self.is_escaped = false;
            return false;
        }
        match char {
            '\\' => self.is_escaped = true,
            '"' => self.is_in_quotes = !self.is_in_quotes,
            _ if self.is_in_quotes => {}
            '[' => self.brackets += 1,
            ']' => self.brackets = self.brackets.saturating_sub(1),
            _ if self.brackets > 0 => {}
            '(' => self.parens += 1,
            ')' => self.parens = self.parens.saturating_sub(1),
            _ => {}
        }
        !self.is_in_quotes && self.brackets == 0 && self.parens == 0
    }
}

/// `+(a)rest` as its body and what comes after it.
fn repeated_group(text: &str) -> Option<(&str, &str)> {
    let group = text.strip_prefix(['+', '*']).filter(|group| group.starts_with('('))?;
    let mut nesting = Nesting::default();
    let end = group.find(|char| nesting.is_outside(char) && char == ')')?;
    Some((&group[1..end], &group[end + 1..]))
}

/// The source for `*(a)*(b)`, which is `[ab]*`. Port of `getStarExtglobSequenceOutput`.
fn repeated_chars(branch: &str) -> Option<String> {
    let mut chars = vec![];
    let mut rest = branch;
    while !rest.is_empty() {
        let (body, after) = repeated_group(rest).filter(|_| rest.starts_with('*'))?;
        let [body] = split_branches(body)[..] else { return None };
        let name = plain_name(body)?;
        // An emoji is two characters in JavaScript
        if name.encode_utf16().count() != 1 {
            return None;
        }
        chars.push(escape_regex(&name));
        rest = after;
    }
    match &*chars {
        [] => None,
        [char] => Some(format!("{char}*")),
        chars => Some(format!("[{}]*", chars.concat())),
    }
}

/// Whether two branches repeat the same character. Port of `hasRepeatedCharPrefixOverlap`.
fn repeat_same_char(branches: &[&str]) -> bool {
    let mut seen = vec![];
    branches.iter().filter_map(|branch| plain_name(branch)).any(|name| {
        let first = name.chars().next().filter(|first| first.len_utf16() == 1);
        let Some(first) = first.filter(|first| name.chars().all(|char| char == *first)) else {
            return false;
        };
        let is_known = seen.contains(&first);
        seen.push(first);
        is_known
    })
}

/// A branch without wildcards and groups, or such a one in `@(…)`. Port of `normalizeSimpleBranch`.
fn plain_name(branch: &str) -> Option<String> {
    let inside = branch.strip_prefix("@(").and_then(|rest| rest.strip_suffix(')'));
    let is_simple = |char: char| !r"\()[]{}|".contains(char);
    let inside = inside.filter(|text| !text.is_empty() && text.chars().all(is_simple));
    let mut name = String::new();
    let mut chars = inside.unwrap_or(branch).chars();
    while let Some(char) = chars.next() {
        match char {
            '\\' => name.push(chars.next().unwrap_or('\\')),
            '?' | '*' | '+' | '@' | '!' | '(' | ')' | '[' | ']' | '{' | '}' => return None,
            char => name.push(char),
        }
    }
    Some(name)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Start,
    Text,
    Paren,
    Bracket,
    Brace,
    Comma,
    Slash,
    Dot,
    /// Two dots or more in braces.
    Dots,
    /// `@` in front of a group.
    At,
    Star,
    /// `**`
    Globstar,
    /// Three stars or more.
    Stars,
    Other,
}

#[derive(Debug)]
struct Token {
    kind: Kind,
    value: String,
    /// The source, if it is not the value.
    output: Option<String>,
}

impl Token {
    fn source(&self) -> &str {
        self.output.as_deref().unwrap_or(&self.value)
    }
}

/// A group with a sign in front of it, such as `!(a|b)`.
#[derive(Debug)]
struct Extglob {
    sign: char,
    /// The values of the tokens in it, without the ones of groups in it.
    inner: String,
    /// The `parens` of the parser in front of it.
    parens: isize,
    /// Where the sign is in the glob.
    start: usize,
    /// Where the sign is in the tokens.
    token: usize,
}

#[derive(Debug)]
struct Brace {
    /// Where it is in the tokens.
    token: usize,
    /// The source in front of it.
    source: String,
    has_comma: bool,
    has_dots: bool,
}

#[derive(Debug)]
struct Parser<'g> {
    input: &'g [char],
    /// Where the next character is.
    next: usize,
    tokens: Vec<Token>,
    source: String,
    /// The tokens have the right source, and `source` does not.
    is_outdated: bool,
    is_in_brackets: bool,
    /// The brackets hold a class such as `[:alpha:]`.
    has_posix_class: bool,
    is_in_quotes: bool,
    /// A `)` without a `(` makes it negative.
    parens: isize,
    /// The open `(` and `{`. Any `)` closes the last one.
    groups: Vec<char>,
    extglobs: Vec<Extglob>,
    braces: Vec<Brace>,
}

impl<'g> Parser<'g> {
    fn new(input: &'g [char]) -> Self {
        Self {
            input,
            next: 0,
            tokens: vec![Token {
                kind: Kind::Start,
                value: String::new(),
                output: Some(String::new()),
            }],
            source: String::new(),
            is_outdated: false,
            is_in_brackets: false,
            has_posix_class: false,
            is_in_quotes: false,
            parens: 0,
            groups: vec![],
            extglobs: vec![],
            braces: vec![],
        }
    }

    /// `parse(input, options).output`
    fn parse(mut self) -> Option<String> {
        while let Some(char) = self.ahead(0) {
            self.next += 1;
            self.read(char)?;
        }
        if self.is_outdated {
            return Some(self.tokens.iter().map(Token::source).collect());
        }
        if self.is_in_brackets {
            self.escape_last('[');
        }
        for _ in 0..self.parens {
            self.escape_last('(');
        }
        for _ in 0..self.braces.len() {
            self.escape_last('{');
        }
        Some(self.source)
    }

    /// `utils.escapeLast(output, char)`
    fn escape_last(&mut self, char: char) {
        let last = self.source.rmatch_indices(char).map(|(at, _)| at);
        if let Some(at) = last.into_iter().find(|at| !self.source[..*at].ends_with('\\')) {
            self.source.insert(at, '\\');
        }
    }

    fn ahead(&self, distance: usize) -> Option<char> {
        self.input.get(self.next + distance).copied()
    }

    fn remaining(&self) -> &'g [char] {
        &self.input[self.next.min(self.input.len())..]
    }

    fn previous(&mut self) -> &mut Token {
        self.tokens.last_mut().expect("the first token stays")
    }

    fn push(&mut self, kind: Kind, value: &str, output: Option<&str>) {
        // `**` next to a name is the same as `*`
        if self.previous().kind == Kind::Globstar
            && match kind {
                Kind::Slash | Kind::Paren | Kind::At | Kind::Brace => false,
                Kind::Comma => self.braces.is_empty(),
                _ => true,
            }
        {
            self.cut(self.tokens.last().map_or(0, |star| star.source().len()));
            self.set_star(Kind::Star, STAR);
        }
        if kind != Kind::Paren
            && let Some(extglob) = self.extglobs.last_mut()
        {
            extglob.inner += value;
        }
        self.source += output.unwrap_or(value);
        let previous = self.previous();
        if kind == Kind::Text && previous.kind == Kind::Text {
            previous.value += value;
            // The original forgets the text in front here, and what the value means
            previous.output.get_or_insert_default().push_str(value);
            return;
        }
        let output = output.map(str::to_string);
        self.tokens.push(Token { kind, value: value.to_string(), output });
    }

    /// Adds to the token before, and to the source as it is.
    fn extend(&mut self, value: &str) {
        self.previous().value += value;
        self.source += value;
    }

    /// Takes characters from the end of the source.
    fn cut(&mut self, count: usize) {
        for _ in 0..count {
            self.source.pop();
        }
    }

    /// Gives the token before, which is a star, another meaning.
    fn set_star(&mut self, kind: Kind, output: &str) {
        self.source += output;
        let previous = self.previous();
        previous.kind = kind;
        previous.value = if kind == Kind::Star { "*" } else { "**" }.to_string();
        previous.output = Some(output.to_string());
    }

    fn read(&mut self, char: char) -> Option<()> {
        let mut value = char.to_string();
        if char == '\0' {
            return Some(());
        }
        if char == '\\' {
            match self.ahead(0) {
                Some('/' | '.' | ';') => return Some(()),
                None => {
                    self.push(Kind::Text, r"\\", None);
                    return Some(());
                }
                Some(_) => {}
            }
            let slashes = self.remaining().iter().take_while(|char| **char == '\\').count();
            if slashes > 2 {
                self.next += slashes;
                if slashes % 2 == 1 {
                    value.push('\\');
                }
            }
            value.extend(self.ahead(0));
            self.next += 1;
            if !self.is_in_brackets {
                self.push(Kind::Text, &value, None);
                return Some(());
            }
        }
        let is_first = matches!(&*self.previous().value, "[" | "[^");
        if self.is_in_brackets && (value != "]" || is_first) {
            self.read_in_brackets(&value, is_first);
            return Some(());
        }
        if self.is_in_quotes && char != '"' {
            self.extend(&escape_regex(&value));
            return Some(());
        }
        let is_group = self.ahead(0) == Some('(') && self.ahead(1) != Some('?');
        let previous = self.previous();
        let (previous_kind, is_after_paren) = (previous.kind, previous.value == "(");
        match char {
            '"' => self.is_in_quotes = !self.is_in_quotes,
            '(' => {
                self.parens += 1;
                self.groups.push('(');
                self.push(Kind::Paren, "(", None);
            }
            ')' => self.read_close_paren()?,
            '[' if self.remaining().contains(&']') => {
                self.is_in_brackets = true;
                self.has_posix_class = false;
                self.push(Kind::Bracket, "[", None);
            }
            '[' => self.push(Kind::Bracket, r"\[", None),
            ']' if self.is_in_brackets => self.read_close_bracket(),
            ']' => self.push(Kind::Text, "]", Some(r"\]")),
            '{' => {
                self.braces.push(Brace {
                    token: self.tokens.len(),
                    source: self.source.clone(),
                    has_comma: false,
                    has_dots: false,
                });
                self.groups.push('{');
                self.push(Kind::Brace, "{", Some("("));
            }
            '}' => self.read_close_brace(),
            ',' => {
                let brace = self.braces.last_mut().filter(|_| self.groups.last() == Some(&'{'));
                let output = if brace.is_some() { "|" } else { "," };
                if let Some(brace) = brace {
                    brace.has_comma = true;
                }
                self.push(Kind::Comma, ",", Some(output));
            }
            '/' => self.push(Kind::Slash, "/", Some(r"\/")),
            '.' if previous_kind == Kind::Dot
                && let Some(brace) = self.braces.last_mut() =>
            {
                brace.has_dots = true;
                let previous = self.previous();
                previous.kind = Kind::Dots;
                previous.output.get_or_insert_default().push('.');
            }
            '.' => {
                let is_in_group = self.braces.len().cast_signed() + self.parens != 0;
                let is_first = matches!(previous_kind, Kind::Start | Kind::Slash);
                let kind = if is_in_group || is_first { Kind::Dot } else { Kind::Text };
                self.push(kind, ".", Some(r"\."));
            }
            '?' if is_group && !is_after_paren => self.open_extglob('?'),
            '?' if previous_kind == Kind::Paren => {
                let next = self.ahead(0);
                let is_literal = is_after_paren && !matches!(next, Some('!' | '=' | '<' | ':'))
                    || next == Some('<') && !has_look_behind(self.remaining());
                self.push(Kind::Text, "?", Some(if is_literal { r"\?" } else { "?" }));
            }
            '?' => self.push(Kind::Other, "?", Some("[^/]")),
            '!' if opens_group(self.remaining()) => self.open_extglob('!'),
            '+' if is_group => self.open_extglob('+'),
            '+' if is_after_paren => self.push(Kind::Other, "+", Some(r"\+")),
            '+' if self.parens > 0
                || matches!(previous_kind, Kind::Bracket | Kind::Paren | Kind::Brace) =>
            {
                self.push(Kind::Other, "+", None);
            }
            '+' => self.push(Kind::Other, r"\+", None),
            '@' if is_group => self.push(Kind::At, "@", Some("")),
            '@' | '|' => self.push(Kind::Text, &value, None),
            '*' => self.read_star(),
            _ => {
                if matches!(char, '$' | '^') {
                    value.insert(0, '\\');
                }
                let is_plain = |char: &&char| !r"@![].,$*+?^{}()|\/".contains(**char);
                let more = self.remaining().iter().take_while(is_plain).count();
                value.extend(&self.remaining()[..more]);
                self.next += more;
                self.push(Kind::Text, &value, None);
            }
        }
        Some(())
    }

    fn read_in_brackets(&mut self, value: &str, is_first: bool) {
        let previous = self.previous();
        if value == ":"
            && let Some(open) = previous.value.rfind('[').filter(|open| *open > 0)
        {
            let name: String = previous.value[open..].chars().skip(2).collect();
            let has_colon = previous.value.contains(':');
            if let Some(class) = posix_class(&name).filter(|_| has_colon) {
                previous.value.truncate(open);
                previous.value += class;
                self.has_posix_class = true;
                self.is_outdated = true;
                self.next += 1;
                return;
            }
            self.has_posix_class = true;
        }
        let next = self.ahead(0);
        let is_escaped = match value {
            "[" => next != Some(':'),
            "-" => next == Some(']'),
            "]" => is_first,
            _ => false,
        };
        if is_escaped {
            self.extend(r"\");
        }
        self.extend(value);
    }

    fn read_close_bracket(&mut self) {
        self.is_in_brackets = false;
        let has_posix_class = self.has_posix_class;
        let inner = self.previous().value[1..].to_string();
        // `[^a]` does not match a slash
        let excludes_slash = !has_posix_class && inner.starts_with('^') && !inner.contains('/');
        self.extend(if excludes_slash { "/]" } else { "]" });
        if inner.contains(is_regex_char) {
            return;
        }
        // Brackets also stand for themselves, as in the folder `[id]` of a Next.js route
        let value = self.previous().value.clone();
        self.cut(value.chars().count());
        self.previous().value.clear();
        self.extend(&format!("(?:{}|{value})", escape_regex(&value)));
    }

    fn read_close_brace(&mut self) {
        let Some(brace) = self.braces.pop() else {
            self.push(Kind::Text, "}", Some("}"));
            return;
        };
        if brace.has_dots {
            let mut range = vec![];
            while let Some(token) = self.tokens.pop()
                && token.kind != Kind::Brace
            {
                if token.kind != Kind::Dots {
                    range.push(token.value);
                }
            }
            range.sort_unstable();
            let class = format!("[{}]", range.join("-"));
            let output = if EcmaRegex::new(&class, "").is_ok() {
                class
            } else {
                range.iter().map(|part| escape_regex(part)).collect::<Vec<_>>().join("..")
            };
            self.is_outdated = true;
            self.push(Kind::Brace, "}", Some(&output));
        } else if brace.has_comma {
            self.push(Kind::Brace, "}", Some(")"));
        } else {
            // Braces around one name stand for themselves
            self.tokens[brace.token].output = Some(r"\{".to_string());
            self.source = brace.source;
            for token in &self.tokens[brace.token..] {
                let source = token.source();
                self.source += if source.is_empty() { &token.value } else { source };
            }
            self.push(Kind::Brace, r"\}", Some(r"\}"));
        }
        self.groups.pop();
    }

    /// `extglobOpen(type, value)`
    fn open_extglob(&mut self, sign: char) {
        let extglob = Extglob {
            sign,
            inner: String::new(),
            parens: self.parens,
            start: self.next - 1,
            token: self.tokens.len(),
        };
        self.parens += 1;
        self.groups.push('(');
        self.push(Kind::Other, &sign.to_string(), Some(""));
        self.push(Kind::Paren, "(", Some(if sign == '!' { "(?:(?!(?:" } else { "(?:" }));
        self.next += 1;
        self.extglobs.push(extglob);
    }

    fn read_close_paren(&mut self) -> Option<()> {
        let is_extglob = self.extglobs.last().is_some_and(|it| self.parens == it.parens + 1);
        if is_extglob && let Some(extglob) = self.extglobs.pop() {
            self.close_extglob(&extglob)?;
        } else {
            let output = if self.parens == 0 { r"\)" } else { ")" };
            self.push(Kind::Paren, ")", Some(output));
        }
        self.parens -= 1;
        self.groups.pop();
        Some(())
    }

    /// `extglobClose(token)`
    fn close_extglob(&mut self, extglob: &Extglob) -> Option<()> {
        let output = match extglob.sign {
            '!' => return self.close_negated(extglob),
            '?' => ")?",
            sign => {
                let literal: String = self.input[extglob.start..self.next].iter().collect();
                if let Some(output) = replace_slow_group(&literal) {
                    // The original throws if a brace took the sign away
                    let (open, rest) = self.tokens.get_mut(extglob.token..)?.split_first_mut()?;
                    *open = Token { kind: Kind::Text, value: literal, output: Some(output) };
                    for token in rest {
                        token.value.clear();
                        token.output = None;
                    }
                    self.is_outdated = true;
                    ""
                } else if sign == '+' {
                    ")+"
                } else {
                    ")*"
                }
            }
        };
        self.push(Kind::Paren, ")", Some(output));
        Some(())
    }

    fn close_negated(&mut self, extglob: &Extglob) -> Option<()> {
        let inner = &extglob.inner;
        let has_folder = inner.len() > 1 && inner.contains('/');
        let star = if has_folder { GLOBSTAR } else { STAR };
        let rest = self.remaining();
        let is_extension = matches!(rest, ['.', _, ..])
            && !rest[1..].iter().any(|char| matches!(char, '\\' | '/' | '.'));
        let output = if inner.contains('*') && is_extension {
            // The name must not match together with what comes after the group
            format!("){}){star})", Parser::new(rest).parse()?)
        } else if has_folder || rest.iter().all(|char| *char == ')') {
            format!(")$)){star}")
        } else {
            format!(")){star})")
        };
        self.push(Kind::Paren, ")", Some(&output));
        Some(())
    }

    fn read_star(&mut self) {
        let previous_kind = self.previous().kind;
        if matches!(previous_kind, Kind::Globstar | Kind::Stars) {
            let previous = self.previous();
            previous.kind = Kind::Stars;
            previous.value.push('*');
            previous.output = Some(STAR.to_string());
            self.is_outdated = true;
            return;
        }
        if self.ahead(0) == Some('(') && self.ahead(1).is_some_and(|char| char != '?') {
            self.open_extglob('*');
            return;
        }
        if previous_kind != Kind::Star {
            let no_dot = match previous_kind {
                Kind::Slash => Some(r"(?!\.{1,2}(?:\/|$))"),
                Kind::Dot => Some(r"(?!\.{0,1}(?:\/|$))"),
                _ => None,
            };
            if let Some(no_dot) = no_dot {
                // Not the end of a path that `**/` matched
                let one_char = if self.ahead(0) == Some('*') { "" } else { "(?=.)" };
                let no_dot = format!("{no_dot}{one_char}");
                self.source += &no_dot;
                self.previous().output.get_or_insert_default().push_str(&no_dot);
            }
            self.push(Kind::Star, "*", Some(STAR));
            return;
        }

        let prior = self.tokens[self.tokens.len() - 2].kind;
        let is_alone = match prior {
            Kind::Start | Kind::Slash | Kind::Paren => true,
            Kind::Comma | Kind::Brace => !self.braces.is_empty(),
            _ => false,
        };
        if !is_alone {
            self.push(Kind::Star, "*", Some(""));
            return;
        }
        // `**/**` is the same as `**`
        while self.remaining().starts_with(&['/', '*', '*'])
            && matches!(self.ahead(3), None | Some('/'))
        {
            self.next += 3;
        }
        let is_folder = self.ahead(0) == Some('/');
        let is_end = self.ahead(0).is_none();
        let slash = self.tokens.len() - 2;
        let before = slash.checked_sub(1).map_or(Kind::Start, |before| self.tokens[before].kind);
        let is_star_before = matches!(before, Kind::Star | Kind::Globstar | Kind::Stars);
        let mut takes_slash = false;
        self.cut(STAR.len());
        if prior == Kind::Start && (is_folder || is_end) {
            takes_slash = is_folder;
            self.source.clear();
            let folders = format!(r"(?:{GLOBSTAR}\/)?");
            self.set_star(Kind::Globstar, if is_folder { &folders } else { GLOBSTAR });
        } else if prior == Kind::Slash
            && before != Kind::Start
            && (is_folder || is_end && !is_star_before)
        {
            takes_slash = is_folder;
            // `a/**/b` also matches `a/b`, and `a/**` matches `a`
            let end = match self.ahead(1) {
                _ if is_end => "|$)",
                None => r"\/|\/)",
                Some(_) => r"\/|\/|$)",
            };
            let output = self.tokens[slash].source().to_string();
            self.cut(output.len());
            let output = format!("(?:{output}");
            self.source += &output;
            self.tokens[slash].output = Some(output);
            self.set_star(Kind::Globstar, &format!("{GLOBSTAR}{end}"));
        } else {
            self.set_star(Kind::Globstar, GLOBSTAR);
        }
        if takes_slash {
            self.next += 1;
            self.push(Kind::Slash, "/", Some(""));
        }
    }
}

/// `/<([!=]|\w+>)/.test(text)`, for `(?<=a)` and `(?<name>a)`.
fn has_look_behind(text: &[char]) -> bool {
    text.iter().enumerate().filter(|(_, char)| **char == '<').any(|(at, _)| {
        let after = &text[at + 1..];
        let name = after.iter().take_while(|char| is_word(**char)).count();
        matches!(after, ['!' | '=', ..]) || name > 0 && after.get(name) == Some(&'>')
    })
}

#[cfg(test)]
mod test {
    #[test]
    fn test() {
        crate::eslint_parity::port_cases::test("picomatch");
    }
}
