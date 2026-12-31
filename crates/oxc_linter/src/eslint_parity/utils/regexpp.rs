//! `RegExpValidator` of `@eslint-community/regexpp`, which the regex rules of ESLint read a
//! pattern with.
//!
//! Oxc has its own parser, `oxc_regular_expression`. It words errors differently and accepts other
//! patterns, so a rule that must match the original cannot use it. Method names follow the
//! original.
//!
//! A pattern is a list of UTF-16 units here, and every position counts them, as in the original.

use rustc_hash::{FxHashMap, FxHashSet};

use oxc_syntax::identifier::{is_identifier_part, is_identifier_start};

use crate::eslint_parity::utils::{
    js_text::from_units,
    regexpp_unicode::{BINARY_PROPERTIES, GENERAL_CATEGORIES, PROPERTIES_OF_STRINGS, SCRIPTS},
};

/// The newest ECMAScript version that `regexpp` knows, which it uses by default.
pub const LATEST_ECMA_VERSION: u64 = 2025;

/// A `Character` node: one code point, or one UTF-16 unit without `u` and `v`.
#[derive(Debug, Clone, Copy)]
pub struct Character {
    pub start: usize,
    pub end: usize,
    pub value: u32,
}

/// One element of a character class, as far as the rules tell them apart.
#[derive(Debug, Clone, Copy)]
pub enum ClassElement {
    Character(Character),
    /// `CharacterClassRange`, with its two ends.
    Range(Character, Character),
    /// A set such as `\d`, a nested class or a `\q{...}`.
    Other,
}

/// A `CharacterClass` node. A class with `&&` or `--` is another node type and is left out.
#[derive(Debug)]
pub struct CharacterClass {
    pub start: usize,
    pub end: usize,
    pub elements: Vec<ClassElement>,
}

/// What [`parse_pattern`] keeps of a pattern.
#[derive(Debug, Default)]
pub struct Pattern {
    /// In the order in which `visitRegExpAST` enters them.
    pub classes: Vec<CharacterClass>,
}

/// The flags that change how a pattern is read.
#[derive(Debug, Clone, Copy, Default)]
pub struct Mode {
    pub unicode: bool,
    pub unicode_sets: bool,
}

impl Mode {
    /// Reads them from the text of the flags, as the rules do with `flags.includes("u")`.
    pub fn of(flags: &str) -> Self {
        Self { unicode: flags.contains('u'), unicode_sets: flags.contains('v') }
    }
}

/// `validatePattern(pattern, undefined, undefined, flags)`.
///
/// @param `source` - The pattern in UTF-16 units.
///
/// @returns The classes of the pattern, or the message of the `SyntaxError` that the original
/// throws.
pub fn parse_pattern(source: &[u16], mode: Mode, ecma_version: u64) -> Result<Pattern, String> {
    let mut validator = Validator::new(source, ecma_version);
    validator.validate_pattern(mode)?;
    Ok(validator.finish())
}

/// The end of the input, `-1` of the original.
const END: i32 = -1;

/// Code points as `i32`, so that the end fits in too.
const fn cp(char: char) -> i32 {
    char as i32
}

/// Whether the contents of a class can match more than one character.
#[derive(Clone, Copy, Default)]
struct Contents {
    may_contain_strings: bool,
}

/// A class that the reader is inside of.
struct OpenClass {
    index: usize,
    /// `&&` or `--` turned it into an `ExpressionCharacterClass`.
    is_expression: bool,
}

/// Names of groups, which ES2025 allows twice in separate alternatives.
#[derive(Default)]
struct GroupNames {
    /// The branch of every alternative: its parent and the first of its siblings.
    branches: Vec<(Option<usize>, usize)>,
    current: usize,
    names: FxHashMap<String, Vec<usize>>,
}

impl GroupNames {
    fn clear(&mut self) {
        self.branches.clear();
        self.branches.push((None, 0));
        self.current = 0;
        self.names.clear();
    }

    fn enter_disjunction(&mut self) {
        let index = self.branches.len();
        self.branches.push((Some(self.current), index));
        self.current = index;
    }

    fn enter_alternative(&mut self, alternative: usize) {
        if alternative > 0 {
            let (parent, base) = self.branches[self.current];
            self.current = self.branches.len();
            self.branches.push((parent, base));
        }
    }

    fn leave_disjunction(&mut self) {
        self.current = self.branches[self.current].0.unwrap_or(0);
    }

    /// `BranchID.areSeparated`: whether the two are alternatives of one disjunction, or inside of
    /// such alternatives.
    fn are_separated(&self, first: usize, second: usize) -> bool {
        // For every branch above `first`: the child on the way down to it
        let mut marked = FxHashMap::default();
        let mut child = None;
        let mut branch = Some(first);
        while let Some(current) = branch {
            marked.insert(current, child);
            child = Some(current);
            branch = self.branches[current].0;
        }
        let mut child: Option<usize> = None;
        let mut branch = Some(second);
        while let Some(current) = branch {
            if let Some(marked_child) = marked.get(&current) {
                return child.is_some_and(|child| {
                    marked_child
                        .is_some_and(|marked| self.branches[marked].1 == self.branches[child].1)
                });
            }
            child = Some(current);
            branch = self.branches[current].0;
        }
        false
    }

    fn has_in_scope(&self, name: &str, is_es2025: bool) -> bool {
        self.names.get(name).is_some_and(|branches| {
            !is_es2025 || branches.iter().any(|branch| !self.are_separated(*branch, self.current))
        })
    }

    fn add(&mut self, name: String) {
        self.names.entry(name).or_default().push(self.current);
    }
}

struct Validator<'s> {
    source: &'s [u16],
    ecma_version: u64,
    index: usize,
    unicode_mode: bool,
    unicode_sets_mode: bool,
    n_flag: bool,
    last_int: f64,
    last_string: String,
    last_assertion_is_quantifiable: bool,
    capturing_parens: f64,
    backreference_names: FxHashSet<String>,
    groups: GroupNames,
    pattern: Pattern,
    open: Vec<OpenClass>,
    /// Classes that turned out to be `ExpressionCharacterClass` nodes.
    expressions: Vec<usize>,
    /// Inside of `\q{...}`, whose characters are no elements of the class.
    is_in_string: bool,
}

type Parse<T = ()> = Result<T, String>;

impl<'s> Validator<'s> {
    fn new(source: &'s [u16], ecma_version: u64) -> Self {
        Self {
            source,
            ecma_version,
            index: 0,
            unicode_mode: false,
            unicode_sets_mode: false,
            n_flag: false,
            last_int: 0.0,
            last_string: String::new(),
            last_assertion_is_quantifiable: false,
            capturing_parens: 0.0,
            backreference_names: FxHashSet::default(),
            groups: GroupNames::default(),
            pattern: Pattern::default(),
            open: Vec::new(),
            expressions: Vec::new(),
            is_in_string: false,
        }
    }

    fn finish(mut self) -> Pattern {
        let mut index = 0;
        let expressions = std::mem::take(&mut self.expressions);
        self.pattern.classes.retain(|_| {
            index += 1;
            !expressions.contains(&(index - 1))
        });
        self.pattern
    }

    fn validate_pattern(&mut self, flags: Mode) -> Parse {
        let unicode = flags.unicode && self.ecma_version >= 2015;
        let unicode_sets = flags.unicode_sets && self.ecma_version >= 2024;
        if unicode && unicode_sets {
            return Err(
                self.message(Mode { unicode, unicode_sets }, "Invalid regular expression flags")
            );
        }
        self.unicode_mode = unicode || unicode_sets;
        self.n_flag = (unicode && self.ecma_version >= 2018) || unicode_sets;
        self.unicode_sets_mode = unicode_sets;
        self.index = 0;
        self.consume_pattern()?;
        // Named groups make `\k` a reference, so the pattern is read a second time
        if !self.n_flag && self.ecma_version >= 2018 && !self.groups.names.is_empty() {
            self.n_flag = true;
            self.index = 0;
            self.consume_pattern()?;
        }
        Ok(())
    }

    fn message(&self, flags: Mode, message: &str) -> String {
        let pattern = from_units(self.source.iter().copied());
        let unicode = if flags.unicode { "u" } else { "" };
        let unicode_sets = if flags.unicode_sets { "v" } else { "" };
        format!("Invalid regular expression: /{pattern}/{unicode}{unicode_sets}: {message}")
    }

    fn error(&self, message: &str) -> String {
        let flags = Mode {
            unicode: self.unicode_mode && !self.unicode_sets_mode,
            unicode_sets: self.unicode_sets_mode,
        };
        self.message(flags, message)
    }

    fn raise<T>(&self, message: &str) -> Parse<T> {
        Err(self.error(message))
    }

    /// `strict`, which no rule asks for, so only the Unicode modes are strict.
    fn strict(&self) -> bool {
        self.unicode_mode
    }

    // #region The reader

    /// The code point at an offset, and how many units it takes.
    fn read(&self, index: usize) -> (i32, usize) {
        let Some(&unit) = self.source.get(index) else { return (END, 1) };
        if self.unicode_mode
            && (0xD800..0xDC00).contains(&unit)
            && let Some(&trail) = self.source.get(index + 1)
            && (0xDC00..0xE000).contains(&trail)
        {
            let code_point =
                0x10000 + ((i32::from(unit) - 0xD800) << 10) + (i32::from(trail) - 0xDC00);
            return (code_point, 2);
        }
        (i32::from(unit), 1)
    }

    /// The code point `skip` code points ahead.
    fn peek(&self, skip: usize) -> i32 {
        let mut index = self.index;
        for _ in 0..skip {
            index += self.read(index).1;
        }
        self.read(index).0
    }

    fn current(&self) -> i32 {
        self.read(self.index).0
    }

    fn advance(&mut self) {
        let (code_point, width) = self.read(self.index);
        if code_point != END {
            self.index += width;
        }
    }

    fn eat(&mut self, code_point: char) -> bool {
        let is_next = self.current() == cp(code_point);
        if is_next {
            self.advance();
        }
        is_next
    }

    fn eat_all(&mut self, text: &str) -> bool {
        let start = self.index;
        if text.chars().all(|char| self.eat(char)) {
            return true;
        }
        self.index = start;
        false
    }

    // #endregion

    // #region The tree

    fn add_element(&mut self, element: ClassElement) {
        if let Some(class) = self.open.last() {
            self.pattern.classes[class.index].elements.push(element);
        }
    }

    fn on_character(&mut self, start: usize, value: i32) {
        if !self.is_in_string {
            let value = u32::try_from(value).unwrap_or_default();
            self.add_element(ClassElement::Character(Character { start, end: self.index, value }));
        }
    }

    /// Puts the two ends that were just read, and the `-` without `v`, into one range.
    fn on_range(&mut self) {
        let Some(class) = self.open.last() else { return };
        let elements = &mut self.pattern.classes[class.index].elements;
        let max = elements.pop();
        if !self.unicode_sets_mode {
            elements.pop();
        }
        let min = elements.pop();
        if let (Some(ClassElement::Character(min)), Some(ClassElement::Character(max))) = (min, max)
        {
            elements.push(ClassElement::Range(min, max));
        }
    }

    fn on_class_enter(&mut self, start: usize) {
        let index = self.pattern.classes.len();
        self.pattern.classes.push(CharacterClass { start, end: start, elements: Vec::new() });
        self.open.push(OpenClass { index, is_expression: false });
    }

    fn on_class_leave(&mut self) {
        let Some(class) = self.open.pop() else { return };
        self.pattern.classes[class.index].end = self.index;
        if class.is_expression {
            self.expressions.push(class.index);
        }
        self.add_element(ClassElement::Other);
    }

    fn on_class_operation(&mut self) {
        if let Some(class) = self.open.last_mut() {
            class.is_expression = true;
        }
    }

    // #endregion

    fn consume_pattern(&mut self) -> Parse {
        self.capturing_parens = self.count_capturing_parens();
        self.groups.clear();
        self.backreference_names.clear();
        self.pattern.classes.clear();
        self.open.clear();
        self.expressions.clear();
        self.consume_disjunction()?;
        let code_point = self.current();
        if code_point != END {
            return match u8::try_from(code_point).map(char::from) {
                Ok(')') => self.raise("Unmatched ')'"),
                Ok('\\') => self.raise("\\ at end of pattern"),
                Ok(']' | '}') => self.raise("Lone quantifier brackets"),
                _ => {
                    let char = Self::text_of(code_point);
                    self.raise(&format!("Unexpected character '{char}'"))
                }
            };
        }
        if self.backreference_names.iter().any(|name| !self.groups.names.contains_key(name)) {
            return self.raise("Invalid named capture referenced");
        }
        Ok(())
    }

    /// `String.fromCodePoint(cp)`, also for half of an emoji.
    fn text_of(code_point: i32) -> String {
        let code_point = u32::try_from(code_point).unwrap_or_default();
        match u16::try_from(code_point) {
            Ok(unit) => from_units([unit]),
            Err(_) => char::from_u32(code_point).map_or_else(String::new, String::from),
        }
    }

    fn count_capturing_parens(&mut self) -> f64 {
        let start = self.index;
        let mut in_class = false;
        let mut escaped = false;
        let mut count = 0.0;
        while self.current() != END {
            let code_point = self.current();
            if escaped {
                escaped = false;
            } else if code_point == cp('\\') {
                escaped = true;
            } else if code_point == cp('[') {
                in_class = true;
            } else if code_point == cp(']') {
                in_class = false;
            } else if code_point == cp('(')
                && !in_class
                && (self.peek(1) != cp('?')
                    || (self.peek(2) == cp('<')
                        && self.peek(3) != cp('=')
                        && self.peek(3) != cp('!')))
            {
                count += 1.0;
            }
            self.advance();
        }
        self.index = start;
        count
    }

    fn consume_disjunction(&mut self) -> Parse {
        // The original has no limit, and overflows the stack much later than this
        if self.groups.branches.len() > 20_000 {
            return self.raise("Regular expression too large");
        }
        self.groups.enter_disjunction();
        let mut alternative = 0;
        loop {
            self.consume_alternative(alternative)?;
            alternative += 1;
            if !self.eat('|') {
                break;
            }
        }
        if self.consume_quantifier(true)? {
            return self.raise("Nothing to repeat");
        }
        if self.eat('{') {
            return self.raise("Lone quantifier brackets");
        }
        self.groups.leave_disjunction();
        Ok(())
    }

    fn consume_alternative(&mut self, alternative: usize) -> Parse {
        self.groups.enter_alternative(alternative);
        while self.current() != END && self.consume_term()? {}
        Ok(())
    }

    fn consume_term(&mut self) -> Parse<bool> {
        if self.unicode_mode || self.strict() {
            return Ok(self.consume_assertion()?
                || (self.consume_atom()? && self.consume_optional_quantifier()?));
        }
        Ok((self.consume_assertion()?
            && (!self.last_assertion_is_quantifiable || self.consume_optional_quantifier()?))
            || (self.consume_extended_atom()? && self.consume_optional_quantifier()?))
    }

    fn consume_optional_quantifier(&mut self) -> Parse<bool> {
        self.consume_quantifier(false)?;
        Ok(true)
    }

    fn consume_assertion(&mut self) -> Parse<bool> {
        let start = self.index;
        self.last_assertion_is_quantifiable = false;
        if self.eat('^') || self.eat('$') || self.eat_all("\\B") || self.eat_all("\\b") {
            return Ok(true);
        }
        if self.eat_all("(?") {
            let lookbehind = self.ecma_version >= 2018 && self.eat('<');
            if self.eat('=') || self.eat('!') {
                self.consume_disjunction()?;
                if !self.eat(')') {
                    return self.raise("Unterminated group");
                }
                self.last_assertion_is_quantifiable = !lookbehind && !self.strict();
                return Ok(true);
            }
            self.index = start;
        }
        Ok(false)
    }

    fn consume_quantifier(&mut self, no_consume: bool) -> Parse<bool> {
        if !(self.eat('*')
            || self.eat('+')
            || self.eat('?')
            || self.eat_braced_quantifier(no_consume)?)
        {
            return Ok(false);
        }
        self.eat('?');
        Ok(true)
    }

    fn eat_braced_quantifier(&mut self, no_error: bool) -> Parse<bool> {
        let start = self.index;
        if !self.eat('{') {
            return Ok(false);
        }
        if self.eat_decimal_digits() {
            let min = self.last_int;
            let mut max = min;
            if self.eat(',') {
                max = if self.eat_decimal_digits() { self.last_int } else { f64::INFINITY };
            }
            if self.eat('}') {
                if !no_error && max < min {
                    return self.raise("numbers out of order in {} quantifier");
                }
                return Ok(true);
            }
        }
        if !no_error && (self.unicode_mode || self.strict()) {
            return self.raise("Incomplete quantifier");
        }
        self.index = start;
        Ok(false)
    }

    fn consume_atom(&mut self) -> Parse<bool> {
        Ok(self.consume_pattern_character()
            || self.eat('.')
            || self.consume_reverse_solidus_atom_escape()?
            || self.consume_character_class()?.is_some()
            || self.consume_capturing_group()?
            || self.consume_uncapturing_group()?)
    }

    fn consume_reverse_solidus_atom_escape(&mut self) -> Parse<bool> {
        let start = self.index;
        if self.eat('\\') {
            if self.consume_atom_escape()? {
                return Ok(true);
            }
            self.index = start;
        }
        Ok(false)
    }

    fn consume_uncapturing_group(&mut self) -> Parse<bool> {
        let start = self.index;
        if !self.eat_all("(?") {
            return Ok(false);
        }
        if self.ecma_version >= 2025 {
            self.consume_modifiers()?;
        }
        if !self.eat(':') {
            self.index = start + 1;
            return self.raise("Invalid group");
        }
        self.consume_disjunction()?;
        if !self.eat(')') {
            return self.raise("Unterminated group");
        }
        Ok(true)
    }

    fn eat_modifiers(&mut self) -> bool {
        let start = self.index;
        while self.eat('i') || self.eat('m') || self.eat('s') {}
        self.index != start
    }

    /// `parseModifiers`, which refuses a flag that comes twice.
    fn parse_modifiers(&self, start: usize, end: usize) -> Parse<Vec<u16>> {
        let mut flags = Vec::new();
        for &unit in &self.source[start..end] {
            if flags.contains(&unit) {
                let flag = from_units([unit]);
                return self.raise(&format!("Duplicated flag '{flag}'"));
            }
            flags.push(unit);
        }
        Ok(flags)
    }

    fn consume_modifiers(&mut self) -> Parse {
        let start = self.index;
        let has_add_modifiers = self.eat_modifiers();
        let add_modifiers_end = self.index;
        let has_hyphen = self.eat('-');
        if !has_add_modifiers && !has_hyphen {
            return Ok(());
        }
        let add = self.parse_modifiers(start, add_modifiers_end)?;
        if has_hyphen {
            let modifiers_start = self.index;
            if !self.eat_modifiers() && !has_add_modifiers && self.current() == cp(':') {
                return self.raise("Invalid empty flags");
            }
            let remove = self.parse_modifiers(modifiers_start, self.index)?;
            // In the order of the original's flag object: `i`, `m`, `s`
            for flag in ['i', 'm', 's'] {
                let unit = u16::try_from(cp(flag)).unwrap_or_default();
                if add.contains(&unit) && remove.contains(&unit) {
                    return self.raise(&format!("Duplicated flag '{flag}'"));
                }
            }
        }
        Ok(())
    }

    fn consume_capturing_group(&mut self) -> Parse<bool> {
        let start = self.index;
        if !self.eat('(') {
            return Ok(false);
        }
        let is_named = self.ecma_version >= 2018 && self.consume_group_specifier()?;
        if !is_named && self.current() == cp('?') {
            self.index = start;
            return Ok(false);
        }
        self.consume_disjunction()?;
        if !self.eat(')') {
            return self.raise("Unterminated group");
        }
        Ok(true)
    }

    fn consume_extended_atom(&mut self) -> Parse<bool> {
        Ok(self.eat('.')
            || self.consume_reverse_solidus_atom_escape()?
            || self.consume_reverse_solidus_followed_by_c()
            || self.consume_character_class()?.is_some()
            || self.consume_capturing_group()?
            || self.consume_uncapturing_group()?
            || self.consume_invalid_braced_quantifier()?
            || self.consume_extended_pattern_character())
    }

    fn consume_reverse_solidus_followed_by_c(&mut self) -> bool {
        let is_next = self.current() == cp('\\') && self.peek(1) == cp('c');
        if is_next {
            self.advance();
        }
        is_next
    }

    fn consume_invalid_braced_quantifier(&mut self) -> Parse<bool> {
        if self.eat_braced_quantifier(true)? {
            return self.raise("Nothing to repeat");
        }
        Ok(false)
    }

    /// Whether the code point is one of the characters that have a meaning in a pattern.
    fn is_one_of(code_point: i32, characters: &str) -> bool {
        characters.chars().any(|char| code_point == cp(char))
    }

    fn consume_pattern_character(&mut self) -> bool {
        let code_point = self.current();
        let is_next = code_point != END && !Self::is_one_of(code_point, "^$\\.*+?()[]{}|");
        if is_next {
            self.advance();
        }
        is_next
    }

    fn consume_extended_pattern_character(&mut self) -> bool {
        let code_point = self.current();
        let is_next = code_point != END && !Self::is_one_of(code_point, "^$\\.*+?()[|");
        if is_next {
            self.advance();
        }
        is_next
    }

    fn consume_group_specifier(&mut self) -> Parse<bool> {
        let start = self.index;
        if self.eat('?') {
            if self.eat_group_name()? {
                if !self.groups.has_in_scope(&self.last_string, self.ecma_version >= 2025) {
                    let name = self.last_string.clone();
                    self.groups.add(name);
                    return Ok(true);
                }
                return self.raise("Duplicate capture group name");
            }
            self.index = start;
        }
        Ok(false)
    }

    fn consume_atom_escape(&mut self) -> Parse<bool> {
        if self.consume_backreference()?
            || self.consume_character_class_escape()?.is_some()
            || self.consume_character_escape()?
            || (self.n_flag && self.consume_k_group_name()?)
        {
            return Ok(true);
        }
        if self.strict() || self.unicode_mode {
            return self.raise("Invalid escape");
        }
        Ok(false)
    }

    fn consume_backreference(&mut self) -> Parse<bool> {
        let start = self.index;
        if self.eat_decimal_escape() {
            if self.last_int <= self.capturing_parens {
                return Ok(true);
            }
            if self.strict() || self.unicode_mode {
                return self.raise("Invalid escape");
            }
            self.index = start;
        }
        Ok(false)
    }

    /// A set such as `\d` or `\p{L}`. Called after the `\`.
    fn consume_character_class_escape(&mut self) -> Parse<Option<Contents>> {
        if ['d', 'D', 's', 'S', 'w', 'W'].into_iter().any(|char| self.eat(char)) {
            self.last_int = -1.0;
            self.add_element(ClassElement::Other);
            return Ok(Some(Contents::default()));
        }
        let mut negate = false;
        if self.unicode_mode
            && self.ecma_version >= 2018
            && (self.eat('p') || {
                negate = self.eat('P');
                negate
            })
        {
            self.last_int = -1.0;
            if self.eat('{')
                && let Some(may_contain_strings) = self.eat_unicode_property_value_expression()?
                && self.eat('}')
            {
                if negate && may_contain_strings {
                    return self.raise("Invalid property name");
                }
                self.add_element(ClassElement::Other);
                return Ok(Some(Contents { may_contain_strings }));
            }
            return self.raise("Invalid property name");
        }
        Ok(None)
    }

    /// One escaped character. Called after the `\`.
    fn consume_character_escape(&mut self) -> Parse<bool> {
        let start = self.index;
        if self.eat_control_escape()
            || self.eat_c_control_letter()
            || self.eat_zero()
            || self.eat_hex_escape_sequence()?
            || self.eat_unicode_escape_sequence(false)?
            || (!self.strict() && !self.unicode_mode && self.eat_legacy_octal_escape_sequence())
            || self.eat_identity_escape()
        {
            #[expect(clippy::cast_possible_truncation, reason = "a code point")]
            self.on_character(start - 1, self.last_int as i32);
            return Ok(true);
        }
        Ok(false)
    }

    fn consume_k_group_name(&mut self) -> Parse<bool> {
        if self.eat('k') {
            if self.eat_group_name()? {
                self.backreference_names.insert(self.last_string.clone());
                return Ok(true);
            }
            return self.raise("Invalid named reference");
        }
        Ok(false)
    }

    fn consume_character_class(&mut self) -> Parse<Option<Contents>> {
        let start = self.index;
        if !self.eat('[') {
            return Ok(None);
        }
        let negate = self.eat('^');
        self.on_class_enter(start);
        let contents = self.consume_class_contents()?;
        if !self.eat(']') {
            if self.current() == END {
                return self.raise("Unterminated character class");
            }
            return self.raise("Invalid character in character class");
        }
        if negate && contents.may_contain_strings {
            return self.raise("Negated character class may contain strings");
        }
        self.on_class_leave();
        Ok(Some(contents))
    }

    fn consume_class_contents(&mut self) -> Parse<Contents> {
        if self.unicode_sets_mode {
            if self.current() == cp(']') {
                return Ok(Contents::default());
            }
            return self.consume_class_set_expression();
        }
        let strict = self.strict() || self.unicode_mode;
        loop {
            if !self.consume_class_atom()? {
                break;
            }
            let min = self.last_int;
            if !self.eat('-') {
                continue;
            }
            self.on_character(self.index - 1, cp('-'));
            if !self.consume_class_atom()? {
                break;
            }
            let max = self.last_int;
            #[expect(clippy::float_cmp, reason = "`-1` stands for a set")]
            if min == -1.0 || max == -1.0 {
                if strict {
                    return self.raise("Invalid character class");
                }
                continue;
            }
            if min > max {
                return self.raise("Range out of order in character class");
            }
            self.on_range();
        }
        Ok(Contents::default())
    }

    fn consume_class_atom(&mut self) -> Parse<bool> {
        let start = self.index;
        let code_point = self.current();
        if code_point != END && code_point != cp('\\') && code_point != cp(']') {
            self.advance();
            self.last_int = f64::from(code_point);
            self.on_character(start, code_point);
            return Ok(true);
        }
        if self.eat('\\') {
            if self.consume_class_escape()? {
                return Ok(true);
            }
            if !self.strict() && self.current() == cp('c') {
                self.last_int = f64::from(cp('\\'));
                self.on_character(start, cp('\\'));
                return Ok(true);
            }
            if self.strict() || self.unicode_mode {
                return self.raise("Invalid escape");
            }
            self.index = start;
        }
        Ok(false)
    }

    fn consume_class_escape(&mut self) -> Parse<bool> {
        let start = self.index;
        if self.eat('b') {
            self.last_int = 8.0;
            self.on_character(start - 1, 8);
            return Ok(true);
        }
        if self.unicode_mode && self.eat('-') {
            self.last_int = f64::from(cp('-'));
            self.on_character(start - 1, cp('-'));
            return Ok(true);
        }
        if !self.strict() && !self.unicode_mode && self.current() == cp('c') {
            let next = self.peek(1);
            if (cp('0')..=cp('9')).contains(&next) || next == cp('_') {
                self.advance();
                self.advance();
                self.last_int = f64::from(next % 0x20);
                self.on_character(start - 1, next % 0x20);
                return Ok(true);
            }
        }
        Ok(self.consume_character_class_escape()?.is_some() || self.consume_character_escape()?)
    }

    fn consume_class_set_expression(&mut self) -> Parse<Contents> {
        let start = self.index;
        let mut may_contain_strings = false;
        if self.consume_class_set_character()? {
            if self.consume_class_set_range_from_operator()? {
                self.consume_class_union_right(Contents::default())?;
                return Ok(Contents::default());
            }
        } else if let Some(contents) = self.consume_class_set_operand()? {
            may_contain_strings = contents.may_contain_strings;
        } else {
            let code_point = self.current();
            if code_point == cp('\\') {
                self.advance();
                return self.raise("Invalid escape");
            }
            if code_point == self.peek(1) && Self::is_double_punctuator(code_point) {
                return self.raise("Invalid set operation in character class");
            }
            return self.raise("Invalid character in character class");
        }
        debug_assert!(start <= self.index);
        if self.eat_all("&&") {
            while self.current() != cp('&') {
                let Some(contents) = self.consume_class_set_operand()? else { break };
                self.on_class_operation();
                if !contents.may_contain_strings {
                    may_contain_strings = false;
                }
                if self.eat_all("&&") {
                    continue;
                }
                return Ok(Contents { may_contain_strings });
            }
            return self.raise("Invalid character in character class");
        }
        if self.eat_all("--") {
            while self.consume_class_set_operand()?.is_some() {
                self.on_class_operation();
                if self.eat_all("--") {
                    continue;
                }
                return Ok(Contents { may_contain_strings });
            }
            return self.raise("Invalid character in character class");
        }
        self.consume_class_union_right(Contents { may_contain_strings })
    }

    fn consume_class_union_right(&mut self, left: Contents) -> Parse<Contents> {
        let mut may_contain_strings = left.may_contain_strings;
        loop {
            if self.consume_class_set_character()? {
                self.consume_class_set_range_from_operator()?;
                continue;
            }
            let Some(contents) = self.consume_class_set_operand()? else { break };
            may_contain_strings |= contents.may_contain_strings;
        }
        Ok(Contents { may_contain_strings })
    }

    fn consume_class_set_range_from_operator(&mut self) -> Parse<bool> {
        let current_start = self.index;
        let min = self.last_int;
        if self.eat('-') {
            if self.consume_class_set_character()? {
                let max = self.last_int;
                #[expect(clippy::float_cmp, reason = "`-1` stands for a set")]
                if min == -1.0 || max == -1.0 {
                    return self.raise("Invalid character class");
                }
                if min > max {
                    return self.raise("Range out of order in character class");
                }
                self.on_range();
                return Ok(true);
            }
            self.index = current_start;
        }
        Ok(false)
    }

    fn consume_class_set_operand(&mut self) -> Parse<Option<Contents>> {
        if let Some(contents) = self.consume_nested_class()? {
            return Ok(Some(contents));
        }
        if let Some(contents) = self.consume_class_string_disjunction()? {
            return Ok(Some(contents));
        }
        Ok(self.consume_class_set_character()?.then(Contents::default))
    }

    fn consume_nested_class(&mut self) -> Parse<Option<Contents>> {
        let start = self.index;
        if self.eat('[') {
            let negate = self.eat('^');
            self.on_class_enter(start);
            let contents = self.consume_class_contents()?;
            if !self.eat(']') {
                return self.raise("Unterminated character class");
            }
            if negate && contents.may_contain_strings {
                return self.raise("Negated character class may contain strings");
            }
            self.on_class_leave();
            return Ok(Some(contents));
        }
        if self.eat('\\') {
            if let Some(contents) = self.consume_character_class_escape()? {
                return Ok(Some(contents));
            }
            self.index = start;
        }
        Ok(None)
    }

    fn consume_class_string_disjunction(&mut self) -> Parse<Option<Contents>> {
        if !self.eat_all("\\q{") {
            return Ok(None);
        }
        self.is_in_string = true;
        let mut may_contain_strings = false;
        loop {
            may_contain_strings |= self.consume_class_string()?;
            if !self.eat('|') {
                break;
            }
        }
        self.is_in_string = false;
        if self.eat('}') {
            self.add_element(ClassElement::Other);
            return Ok(Some(Contents { may_contain_strings }));
        }
        self.raise("Unterminated class string disjunction")
    }

    /// One string of `\q{a|bc}`. Returns whether it is not a single character.
    fn consume_class_string(&mut self) -> Parse<bool> {
        let mut count = 0;
        while self.current() != END && self.consume_class_set_character()? {
            count += 1;
        }
        Ok(count != 1)
    }

    fn is_double_punctuator(code_point: i32) -> bool {
        Self::is_one_of(code_point, "&!#$%*+,.:;<=>?@^`~")
    }

    fn consume_class_set_character(&mut self) -> Parse<bool> {
        let start = self.index;
        let code_point = self.current();
        if (code_point != self.peek(1) || !Self::is_double_punctuator(code_point))
            && code_point != END
            && !Self::is_one_of(code_point, "()[]{}/-\\|")
        {
            self.last_int = f64::from(code_point);
            self.advance();
            self.on_character(start, code_point);
            return Ok(true);
        }
        if self.eat('\\') {
            if self.consume_character_escape()? {
                return Ok(true);
            }
            let code_point = self.current();
            if Self::is_one_of(code_point, "&-!#%,:;<=>@`~") {
                self.last_int = f64::from(code_point);
                self.advance();
                self.on_character(start, code_point);
                return Ok(true);
            }
            if self.eat('b') {
                self.last_int = 8.0;
                self.on_character(start, 8);
                return Ok(true);
            }
            self.index = start;
        }
        Ok(false)
    }

    fn eat_group_name(&mut self) -> Parse<bool> {
        if self.eat('<') {
            if self.eat_identifier_name()? && self.eat('>') {
                return Ok(true);
            }
            return self.raise("Invalid capture group name");
        }
        Ok(false)
    }

    fn eat_identifier_name(&mut self) -> Parse<bool> {
        if !self.eat_identifier_char(true)? {
            return Ok(false);
        }
        self.last_string = self.identifier_char();
        while self.eat_identifier_char(false)? {
            let next = self.identifier_char();
            self.last_string.push_str(&next);
        }
        Ok(true)
    }

    fn identifier_char(&self) -> String {
        #[expect(clippy::cast_possible_truncation, reason = "a code point")]
        Self::text_of(self.last_int as i32)
    }

    /// `eatRegExpIdentifierStart` and `eatRegExpIdentifierPart`.
    fn eat_identifier_char(&mut self, is_start: bool) -> Parse<bool> {
        let start = self.index;
        let force_unicode = !self.unicode_mode && self.ecma_version >= 2020;
        let mut code_point = self.current();
        self.advance();
        if code_point == cp('\\') && self.eat_unicode_escape_sequence(force_unicode)? {
            #[expect(clippy::cast_possible_truncation, reason = "a code point")]
            {
                code_point = self.last_int as i32;
            }
        } else if force_unicode
            && (0xD800..0xDC00).contains(&code_point)
            && (0xDC00..0xE000).contains(&self.current())
        {
            code_point = 0x10000 + ((code_point - 0xD800) << 10) + (self.current() - 0xDC00);
            self.advance();
        }
        let char = u32::try_from(code_point).ok().and_then(char::from_u32);
        let is_identifier = char.is_some_and(|char| {
            if is_start { is_identifier_start(char) } else { is_identifier_part(char) }
        });
        if is_identifier {
            self.last_int = f64::from(code_point);
            return Ok(true);
        }
        if self.index != start {
            self.index = start;
        }
        Ok(false)
    }

    fn eat_c_control_letter(&mut self) -> bool {
        let start = self.index;
        if self.eat('c') {
            if self.eat_control_letter() {
                return true;
            }
            self.index = start;
        }
        false
    }

    fn eat_zero(&mut self) -> bool {
        let is_zero = self.current() == cp('0') && !(cp('0')..=cp('9')).contains(&self.peek(1));
        if is_zero {
            self.last_int = 0.0;
            self.advance();
        }
        is_zero
    }

    fn eat_control_escape(&mut self) -> bool {
        for (char, value) in [('f', 12.0), ('n', 10.0), ('r', 13.0), ('t', 9.0), ('v', 11.0)] {
            if self.eat(char) {
                self.last_int = value;
                return true;
            }
        }
        false
    }

    fn eat_control_letter(&mut self) -> bool {
        let code_point = self.current();
        let is_letter = u8::try_from(code_point).is_ok_and(|byte| byte.is_ascii_alphabetic());
        if is_letter {
            self.advance();
            self.last_int = f64::from(code_point % 0x20);
        }
        is_letter
    }

    fn eat_unicode_escape_sequence(&mut self, force_unicode: bool) -> Parse<bool> {
        let start = self.index;
        let unicode = force_unicode || self.unicode_mode;
        if self.eat('u') {
            if (unicode && self.eat_surrogate_pair_escape())
                || self.eat_fixed_hex_digits(4)
                || (unicode && self.eat_code_point_escape())
            {
                return Ok(true);
            }
            if self.strict() || unicode {
                return self.raise("Invalid unicode escape");
            }
            self.index = start;
        }
        Ok(false)
    }

    #[expect(clippy::suboptimal_flops, reason = "JavaScript rounds after each step")]
    fn eat_surrogate_pair_escape(&mut self) -> bool {
        let start = self.index;
        if self.eat_fixed_hex_digits(4) {
            let lead = self.last_int;
            if (55296.0..56320.0).contains(&lead)
                && self.eat('\\')
                && self.eat('u')
                && self.eat_fixed_hex_digits(4)
            {
                let trail = self.last_int;
                if (56320.0..57344.0).contains(&trail) {
                    self.last_int = (lead - 55296.0) * 1024.0 + (trail - 56320.0) + 65536.0;
                    return true;
                }
            }
            self.index = start;
        }
        false
    }

    fn eat_code_point_escape(&mut self) -> bool {
        let start = self.index;
        if self.eat('{') && self.eat_hex_digits() && self.eat('}') && self.last_int <= 1_114_111.0 {
            return true;
        }
        self.index = start;
        false
    }

    fn eat_identity_escape(&mut self) -> bool {
        let code_point = self.current();
        let is_valid = if code_point == END {
            false
        } else if self.unicode_mode {
            Self::is_one_of(code_point, "^$\\.*+?()[]{}|/")
        } else if self.n_flag {
            code_point != cp('c') && code_point != cp('k')
        } else {
            code_point != cp('c')
        };
        if is_valid {
            self.last_int = f64::from(code_point);
            self.advance();
        }
        is_valid
    }

    fn eat_decimal_escape(&mut self) -> bool {
        self.last_int = 0.0;
        if !(cp('1')..=cp('9')).contains(&self.current()) {
            return false;
        }
        self.eat_decimal_digits()
    }

    /// Returns whether the property is one of strings, or `None` if there is no name.
    fn eat_unicode_property_value_expression(&mut self) -> Parse<Option<bool>> {
        let start = self.index;
        if self.eat_property_word(false) && self.eat('=') {
            let key = self.last_string.clone();
            if self.eat_property_word(true) {
                if self.is_valid_property(&key, &self.last_string) {
                    return Ok(Some(false));
                }
                return self.raise("Invalid property name");
            }
        }
        self.index = start;
        if self.eat_property_word(true) {
            let name = self.last_string.as_str();
            if self.is_valid_property("General_Category", name)
                || self.knows(&BINARY_PROPERTIES, name)
            {
                return Ok(Some(false));
            }
            if self.unicode_sets_mode && self.knows(&PROPERTIES_OF_STRINGS, name) {
                return Ok(Some(true));
            }
            return self.raise("Invalid property name");
        }
        Ok(None)
    }

    /// Whether a list of the version that is read has the name.
    fn knows(&self, lists: &[(u64, &[&str])], name: &str) -> bool {
        lists
            .iter()
            .any(|(since, names)| self.ecma_version >= *since && names.binary_search(&name).is_ok())
    }

    fn is_valid_property(&self, name: &str, value: &str) -> bool {
        match name {
            "General_Category" | "gc" => self.knows(&GENERAL_CATEGORIES, value),
            "Script" | "Script_Extensions" | "sc" | "scx" => self.knows(&SCRIPTS, value),
            _ => false,
        }
    }

    /// Reads a name of a property, or with digits a value.
    fn eat_property_word(&mut self, with_digits: bool) -> bool {
        self.last_string.clear();
        while let Ok(byte) = u8::try_from(self.current()) {
            if !(byte.is_ascii_alphabetic()
                || byte == b'_'
                || (with_digits && byte.is_ascii_digit()))
            {
                break;
            }
            self.last_string.push(char::from(byte));
            self.advance();
        }
        !self.last_string.is_empty()
    }

    fn eat_hex_escape_sequence(&mut self) -> Parse<bool> {
        let start = self.index;
        if self.eat('x') {
            if self.eat_fixed_hex_digits(2) {
                return Ok(true);
            }
            if self.unicode_mode || self.strict() {
                return self.raise("Invalid escape");
            }
            self.index = start;
        }
        Ok(false)
    }

    /// The value of the current character as a digit of the given base.
    fn digit(&self, base: u32) -> Option<f64> {
        let char = u32::try_from(self.current()).ok().and_then(char::from_u32)?;
        char.to_digit(base).map(f64::from)
    }

    #[expect(clippy::suboptimal_flops, reason = "JavaScript rounds after each step")]
    fn eat_digits(&mut self, base: u8) -> bool {
        let start = self.index;
        self.last_int = 0.0;
        while let Some(digit) = self.digit(u32::from(base)) {
            self.last_int = f64::from(base) * self.last_int + digit;
            self.advance();
        }
        self.index != start
    }

    fn eat_decimal_digits(&mut self) -> bool {
        self.eat_digits(10)
    }

    fn eat_hex_digits(&mut self) -> bool {
        self.eat_digits(16)
    }

    #[expect(clippy::suboptimal_flops, reason = "JavaScript rounds after each step")]
    fn eat_fixed_hex_digits(&mut self, length: usize) -> bool {
        let start = self.index;
        self.last_int = 0.0;
        for _ in 0..length {
            let Some(digit) = self.digit(16) else {
                self.index = start;
                return false;
            };
            self.last_int = 16.0 * self.last_int + digit;
            self.advance();
        }
        true
    }

    #[expect(clippy::suboptimal_flops, reason = "JavaScript rounds after each step")]
    fn eat_legacy_octal_escape_sequence(&mut self) -> bool {
        if !self.eat_octal_digit() {
            return false;
        }
        let first = self.last_int;
        if self.eat_octal_digit() {
            let second = self.last_int;
            if first <= 3.0 && self.eat_octal_digit() {
                self.last_int += first * 64.0 + second * 8.0;
            } else {
                self.last_int = first * 8.0 + second;
            }
        } else {
            self.last_int = first;
        }
        true
    }

    fn eat_octal_digit(&mut self) -> bool {
        let Some(digit) = self.digit(8) else { return false };
        self.advance();
        self.last_int = digit;
        true
    }
}

#[test]
fn test() {
    crate::eslint_parity::port_cases::test("regexpp");
}
