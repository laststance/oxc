use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;

use lazy_regex::Lazy;

use oxc_ast::{
    AstKind,
    ast::{Argument, Expression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        ecma_regex::EcmaRegex,
        js_text::units,
        reference_tracker::{TraceMap, global_references},
        regexpp::{Character, ClassElement, LATEST_ECMA_VERSION, Mode, Pattern, parse_pattern},
        scope_manager::ecma_version,
        static_value::{Value, static_value, to_string},
    },
    fixer::{RuleFix, RuleFixer},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct NoMisleadingCharacterClass {
    /// Allow characters that are written as an escape.
    allow_escape: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows characters of more than one code point in a character class.
    ///
    /// ### Why is this bad?
    ///
    /// A class matches one code point, so it matches a part of such a character.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// /^[👍]$/.test("👍");
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// /^[👍]$/u.test("👍");
    /// ```
    NoMisleadingCharacterClass,
    eslint,
    correctness,
    tokens,
    suggestion,
    config = NoMisleadingCharacterClass,
    version = "1.100.0",
    short_description =
        "Disallow characters which are made with multiple code points in character class syntax.",
);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProblemKind {
    SurrogatePairWithoutUFlag,
    SurrogatePair,
    CombiningClass,
    EmojiModifier,
    RegionalIndicatorSymbol,
    Zwj,
}

/// In the order in which the original looks for them.
const KINDS: [ProblemKind; 6] = [
    ProblemKind::SurrogatePairWithoutUFlag,
    ProblemKind::SurrogatePair,
    ProblemKind::CombiningClass,
    ProblemKind::EmojiModifier,
    ProblemKind::RegionalIndicatorSymbol,
    ProblemKind::Zwj,
];

impl ProblemKind {
    fn message(self) -> &'static str {
        match self {
            Self::SurrogatePairWithoutUFlag => {
                "Unexpected surrogate pair in character class. Use 'u' flag."
            }
            Self::SurrogatePair => "Unexpected surrogate pair in character class.",
            Self::CombiningClass => "Unexpected combined character in character class.",
            Self::EmojiModifier => "Unexpected modified Emoji in character class.",
            Self::RegionalIndicatorSymbol => "Unexpected national flag in character class.",
            Self::Zwj => "Unexpected joined character sequence in character class.",
        }
    }
}

static COMBINING: Lazy<EcmaRegex> = Lazy::new(|| EcmaRegex::new(r"^\p{M}$", "u").unwrap());

fn is_combining(value: u32) -> bool {
    // The first combining mark is U+0300
    value >= 0x300
        && char::from_u32(value)
            .is_some_and(|char| COMBINING.is_match(char.encode_utf8(&mut [0; 4])))
}

fn is_emoji_modifier(value: u32) -> bool {
    (0x1F3FB..=0x1F3FF).contains(&value)
}

fn is_regional_indicator(value: u32) -> bool {
    (0x1F1E6..=0x1F1FF).contains(&value)
}

/// `/^\\u\{[\da-f]+\}$/iu`.
fn is_code_point_escape(pattern: &[u16], character: Character) -> bool {
    let raw = &pattern[character.start..character.end];
    let is = |unit: u16, chars: &str| chars.encode_utf16().any(|it| it == unit);
    matches!(raw, [backslash, u, open, digits @ .., close]
        if is(*backslash, "\\") && is(*u, "uU") && is(*open, "{") && is(*close, "}")
            && !digits.is_empty()
            && digits.iter().all(|digit| is(*digit, "0123456789abcdefABCDEF")))
}

/// The first and last character of each match.
type Matches = Vec<(Character, Character)>;

/// Adds what one kind finds in a sequence of characters. `None` is an escape that is allowed.
fn find(
    kind: ProblemKind,
    chars: &[Option<Character>],
    all: &[Character],
    pattern: &[u16],
    matches: &mut Matches,
) {
    if kind == ProblemKind::Zwj {
        find_joined(chars, matches);
        return;
    }
    for index in 1..chars.len() {
        let Some(current) = chars[index] else { continue };
        // A combining mark counts also behind an allowed escape
        let previous = if kind == ProblemKind::CombiningClass {
            Some(all[index - 1])
        } else {
            chars[index - 1]
        };
        let Some(previous) = previous else { continue };
        let is_pair = || {
            (0xD800..0xDC00).contains(&previous.value) && (0xDC00..0xE000).contains(&current.value)
        };
        let is_escaped =
            || is_code_point_escape(pattern, previous) || is_code_point_escape(pattern, current);
        let is_match = match kind {
            ProblemKind::SurrogatePairWithoutUFlag => is_pair() && !is_escaped(),
            ProblemKind::SurrogatePair => is_pair() && is_escaped(),
            ProblemKind::CombiningClass => {
                is_combining(current.value) && !is_combining(previous.value)
            }
            ProblemKind::EmojiModifier => {
                is_emoji_modifier(current.value) && !is_emoji_modifier(previous.value)
            }
            ProblemKind::RegionalIndicatorSymbol => {
                is_regional_indicator(current.value) && is_regional_indicator(previous.value)
            }
            ProblemKind::Zwj => false,
        };
        if is_match {
            matches.push((previous, current));
        }
    }
}

/// Characters that U+200D joins, also a chain of more than two.
fn find_joined(chars: &[Option<Character>], matches: &mut Matches) {
    let mut sequence: Option<(Character, Character)> = None;
    for window in chars.windows(3) {
        let [Some(previous), Some(joiner), Some(next)] = window else { continue };
        if joiner.value != 0x200D || previous.value == 0x200D || next.value == 0x200D {
            continue;
        }
        match &mut sequence {
            Some((_, last)) if last.start == previous.start => *last = *next,
            _ => {
                matches.extend(sequence.take());
                sequence = Some((*previous, *next));
            }
        }
    }
    matches.extend(sequence);
}

/// The sequences of single characters in the classes, which a set or a range ends.
fn character_sequences(pattern: &Pattern) -> Vec<Vec<Character>> {
    let mut sequences = Vec::new();
    for class in &pattern.classes {
        let mut sequence = Vec::new();
        for element in &class.elements {
            match element {
                ClassElement::Character(character) => sequence.push(*character),
                ClassElement::Range(min, max) => {
                    sequence.push(*min);
                    sequences.push(std::mem::replace(&mut sequence, vec![*max]));
                }
                ClassElement::Other => {
                    if !sequence.is_empty() {
                        sequences.push(std::mem::take(&mut sequence));
                    }
                }
            }
        }
        if !sequence.is_empty() {
            sequences.push(sequence);
        }
    }
    sequences
}

/// One UTF-16 unit of the value of a string or template: where the source writes it, in units.
#[derive(Debug, Clone, Copy)]
struct CodeUnit {
    start: usize,
    end: usize,
}

/// `parseStringLiteral` and `parseTemplateToken` of ESLint's `char-source.js`.
///
/// Like there, `\` in front of half a surrogate pair is an escape of that half alone.
///
/// @param `source` - A string literal or a template without `${`, with its delimiters.
fn code_units(source: &[u16], is_template: bool) -> Vec<CodeUnit> {
    let at = |index: usize| source.get(index).map_or(0, |unit| u32::from(*unit));
    let is = |index: usize, char: char| at(index) == u32::from(char);
    let digit =
        |index: usize, base: u32| char::from_u32(at(index)).and_then(|char| char.to_digit(base));
    let mut units = Vec::new();
    let mut position = 1;
    while position < source.len() {
        let is_end = if is_template {
            is(position, '`') || (is(position, '$') && is(position + 1, '{'))
        } else {
            at(position) == at(0)
        };
        if is_end {
            break;
        }
        let start = position;
        // How many units of the value the source from `start` on gives
        let mut count = 1;
        if is(position, '\\') {
            let escaped = char::from_u32(at(position + 1)).unwrap_or_default();
            position += 2;
            match escaped {
                'x' => position += 2,
                'u' => {
                    let mut end = position + 1;
                    let mut value: u32 = 0;
                    while let Some(digit) = digit(end, 16) {
                        value = value.saturating_mul(16).saturating_add(digit);
                        end += 1;
                    }
                    if is(position, '{') && end > position + 1 && is(end, '}') {
                        position = end + 1;
                        count = if value > 0xFFFF { 2 } else { 1 };
                    } else {
                        position += 4;
                    }
                }
                '0'..='7' => {
                    let longest = if escaped <= '3' { 2 } else { 1 };
                    for _ in 0..longest {
                        if digit(position, 8).is_none() {
                            break;
                        }
                        position += 1;
                    }
                }
                // A line continuation gives no unit
                '\r' => {
                    position += usize::from(is(position, '\n'));
                    count = 0;
                }
                '\n' | '\u{2028}' | '\u{2029}' => count = 0,
                _ => {}
            }
        } else {
            // A template reads `\r\n` as one line break
            let is_crlf = is_template && is(position, '\r') && is(position + 1, '\n');
            position += if is_crlf { 2 } else { 1 };
        }
        for _ in 0..count {
            units.push(CodeUnit { start, end: position });
        }
    }
    units
}

/// The byte offset of a UTF-16 offset. Between the halves of a pair, where no byte offset can
/// point, it is the start of the character.
fn byte_offset(text: &str, offset: usize) -> usize {
    let mut units = 0;
    for (byte, char) in text.char_indices() {
        units += char.len_utf16();
        if units > offset {
            return byte;
        }
    }
    text.len()
}

/// The node that holds a pattern, as the original tells them apart.
enum Holder {
    RegExp,
    String,
    /// A template without `${}`.
    Template,
    /// A literal that is no string, such as a number.
    Literal,
    /// Any other expression, whose characters have no place in the source.
    Other,
}

/// A pattern with the node that holds it.
struct Source {
    holder: Holder,
    span: Span,
}

impl Source {
    fn of(expression: &Expression) -> Self {
        let expression = expression.without_parentheses();
        let holder = match expression {
            Expression::RegExpLiteral(_) => Holder::RegExp,
            Expression::StringLiteral(_) => Holder::String,
            Expression::TemplateLiteral(template) if template.expressions.is_empty() => {
                Holder::Template
            }
            Expression::NumericLiteral(_)
            | Expression::BooleanLiteral(_)
            | Expression::NullLiteral(_)
            | Expression::BigIntLiteral(_) => Holder::Literal,
            _ => Holder::Other,
        };
        Self { holder, span: expression.span() }
    }

    fn code_units(&self, ctx: &LintContext) -> Vec<CodeUnit> {
        let is_template = match self.holder {
            Holder::String => false,
            Holder::Template => true,
            _ => return Vec::new(),
        };
        let text: Vec<u16> = ctx.source_range(self.span).encode_utf16().collect();
        code_units(&text, is_template)
    }

    /// The range of a match in the source, or `None` to report the whole node.
    fn location(
        &self,
        units: &[CodeUnit],
        (first, last): (Character, Character),
        ctx: &LintContext,
    ) -> Option<Span> {
        let (start, end) = match self.holder {
            Holder::Other => return None,
            Holder::String | Holder::Template => {
                (units.get(first.start)?.start, units.get(last.end - 1)?.end)
            }
            // The original counts from behind the first character of the literal
            Holder::RegExp | Holder::Literal => (first.start + 1, last.end + 1),
        };
        let text = ctx.source_range(self.span);
        #[expect(clippy::cast_possible_truncation, reason = "a file is not larger than 4 GB")]
        let offset = |units: usize| self.span.start + byte_offset(text, units) as u32;
        Some(Span::new(offset(start), offset(end)))
    }

    /// Whether the character is an escape that `allowEscape` allows.
    fn is_allowed_escape(
        &self,
        units: &[CodeUnit],
        character: Character,
        pattern: &[u16],
        ctx: &LintContext,
    ) -> bool {
        let source: Vec<u16> = match self.holder {
            Holder::RegExp => pattern[character.start..character.end].to_vec(),
            Holder::String | Holder::Template => {
                let (Some(first), Some(last)) =
                    (units.get(character.start), units.get(character.end - 1))
                else {
                    return false;
                };
                let text = ctx.source_range(self.span).encode_utf16();
                text.skip(first.start).take(last.end - first.start).collect()
            }
            _ => return false,
        };
        let backslash = u16::from(b'\\');
        if source.first() != Some(&backslash) {
            return false;
        }
        // `/(?<=^\\+).$/`: the last character, if only backslashes come before it
        let backslashes = source.iter().take_while(|unit| **unit == backslash).count();
        let last: Option<u32> = if backslashes == source.len() {
            (source.len() > 1).then_some(u32::from(backslash))
        } else {
            let rest = &source[backslashes..];
            let mut chars = char::decode_utf16(rest.iter().copied());
            match (chars.next(), chars.next()) {
                (Some(Ok(char)), None) => Some(u32::from(char)),
                (Some(Err(half)), None) => Some(u32::from(half.unpaired_surrogate())),
                _ => None,
            }
        };
        last != Some(character.value)
    }
}

/// What makes the pattern valid with `u`, if it is.
fn is_valid_with_unicode_flag(pattern: &[u16], ctx: &LintContext) -> bool {
    let version = ecma_version(ctx);
    let mode = Mode { unicode: true, unicode_sets: false };
    version > 5 && parse_pattern(pattern, mode, version.min(LATEST_ECMA_VERSION)).is_ok()
}

impl NoMisleadingCharacterClass {
    fn verify(
        &self,
        source: &Source,
        pattern: &[u16],
        flags: &str,
        unicode_fix: impl Fn() -> Option<RuleFix>,
        ctx: &LintContext,
    ) {
        let Ok(parsed) = parse_pattern(pattern, Mode::of(flags), LATEST_ECMA_VERSION) else {
            return;
        };
        let sequences = character_sequences(&parsed);
        if sequences.iter().all(|sequence| sequence.len() < 2) {
            return;
        }
        let units = source.code_units(ctx);
        let mut found: [Matches; 6] = Default::default();
        for sequence in &sequences {
            let chars: Vec<Option<Character>> = sequence
                .iter()
                .map(|&character| {
                    let is_allowed = self.allow_escape
                        && source.is_allowed_escape(&units, character, pattern, ctx);
                    (!is_allowed).then_some(character)
                })
                .collect();
            for (kind, matches) in KINDS.into_iter().zip(&mut found) {
                find(kind, &chars, sequence, pattern, matches);
            }
        }
        for (kind, matches) in KINDS.into_iter().zip(found) {
            if matches.is_empty() {
                continue;
            }
            let spans: Vec<Span> = if matches!(source.holder, Holder::Other) {
                vec![source.span]
            } else {
                matches
                    .into_iter()
                    .filter_map(|found| source.location(&units, found, ctx))
                    .collect()
            };
            for span in spans {
                let diagnostic = OxcDiagnostic::warn(kind.message()).with_label(span);
                let fix =
                    (kind == ProblemKind::SurrogatePairWithoutUFlag).then(&unicode_fix).flatten();
                match fix {
                    Some(fix) => ctx.diagnostic_with_suggestions(
                        diagnostic,
                        [fix.with_message("Add unicode 'u' flag to regex.")],
                    ),
                    None => ctx.diagnostic(diagnostic),
                }
            }
        }
    }

    /// Checks one `RegExp(...)` call. Returns a regular expression literal that it took.
    fn check_call<'a>(
        &self,
        call: Span,
        arguments: &'a [Argument<'a>],
        ctx: &LintContext<'a>,
    ) -> Option<NodeId> {
        let pattern_node = arguments.first()?.as_expression()?.without_parentheses();
        let regexp = match pattern_node {
            Expression::RegExpLiteral(literal) => Some(literal),
            _ => None,
        };
        let value = match regexp {
            Some(_) => None,
            None => match static_value(pattern_node, ctx)? {
                Value::RegExp(..) => return None,
                value => Some(value),
            },
        };
        let flags_node = arguments.get(1);
        let (pattern, flags, taken) = match flags_node {
            Some(flags_node) => {
                let (pattern, taken) = match regexp {
                    Some(literal) => {
                        (literal.regex.pattern.text.to_string(), Some(literal.node_id.get()))
                    }
                    None => (to_string(&value?)?, None),
                };
                let flags = flags_node.as_expression().and_then(|flags| {
                    match flags.without_parentheses() {
                        Expression::RegExpLiteral(literal) => Some(literal.regex.to_string()),
                        _ => static_value(flags, ctx).and_then(|value| to_string(&value)),
                    }
                });
                (pattern, flags, taken)
            }
            None if regexp.is_some() => return None,
            None => (to_string(&value?)?, Some(String::new()), None),
        };
        let Some(flags) = flags else { return taken };
        let pattern = units(&pattern);
        let count = arguments.len();
        let flags_node = flags_node.and_then(Argument::as_expression);
        let unicode_fix = || {
            if !is_valid_with_unicode_flag(&pattern, ctx) {
                return None;
            }
            let fixer = RuleFixer::new(FixKind::Suggestion, ctx);
            if count == 1 {
                // In front of the `)`
                let source_code = ctx.source_code();
                let paren = source_code.last_token(call)?;
                let before = source_code.token_before(paren.start())?;
                let text = if before.kind() == Kind::Comma { " \"u\"," } else { ", \"u\"" };
                return Some(fixer.insert_text_after_range(before.span(), text));
            }
            let flags_node = flags_node?.without_parentheses();
            matches!(flags_node, Expression::StringLiteral(_) | Expression::TemplateLiteral(_))
                .then(|| {
                    let span = flags_node.span();
                    fixer.insert_text_after_range(Span::new(span.start, span.end - 1), "u")
                })
        };
        self.verify(&Source::of(pattern_node), &pattern, &flags, unicode_fix, ctx);
        taken
    }
}

/// The names that the original tracks.
const REG_EXP: &[(&str, TraceMap)] = &[("RegExp", TraceMap::CALL_OR_CONSTRUCT)];

impl Rule for NoMisleadingCharacterClass {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        // Literals that a `RegExp` call reads with its own flags
        let mut taken = FxHashSet::default();
        for reference in global_references(ctx, REG_EXP) {
            let (span, arguments) = match ctx.nodes().kind(reference.node) {
                AstKind::CallExpression(call) => (call.span, &call.arguments),
                AstKind::NewExpression(call) => (call.span, &call.arguments),
                _ => continue,
            };
            taken.extend(self.check_call(span, arguments, ctx));
        }
        for node in ctx.nodes() {
            let AstKind::RegExpLiteral(literal) = node.kind() else { continue };
            let pattern = literal.regex.pattern.text.as_str();
            // Only a class can be misleading
            if taken.contains(&node.id()) || !pattern.contains('[') {
                continue;
            }
            let pattern = units(pattern);
            let flags = literal.regex.flags.to_inline_string();
            let source = Source { holder: Holder::RegExp, span: literal.span };
            let unicode_fix = || {
                is_valid_with_unicode_flag(&pattern, ctx).then(|| {
                    RuleFixer::new(FixKind::Suggestion, ctx)
                        .insert_text_after_range(literal.span, "u")
                })
            };
            self.verify(&source, &pattern, flags.as_str(), unicode_fix, ctx);
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoMisleadingCharacterClass>();
}
