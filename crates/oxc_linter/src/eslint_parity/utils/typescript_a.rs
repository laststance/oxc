//! Helpers that the `typescript` rules of this half of the plugin share.

use std::{borrow::Cow, cmp::Ordering};

use oxc_ast::{
    AstKind,
    ast::{Expression, PropertyKey},
};
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_str::JSStr;
use oxc_syntax::{
    identifier::{is_identifier_part, is_identifier_start},
    number::ToJsString,
    operator::UnaryOperator,
};

use crate::context::LintContext;

use super::{
    eslint_react_dom_static_value::{static_value, to_string},
    estree_nodes,
};

/// Whitespace, punctuation and symbols in the order of `Intl.Collator('en')`. The characters of one
/// entry compare as equal. Symbols that are not listed come after these and before the currencies.
const COLLATOR_MARKS: [&str; 108] = [
    "\t",
    "\n",
    "\u{b}",
    "\u{c}",
    "\r",
    "\u{85}",
    " \u{a0}",
    "‾",
    "_‗",
    "-‐‑",
    "‒",
    "–",
    "—",
    "―",
    "⁓",
    ",",
    ";",
    "⁏",
    ":",
    "!",
    "¡",
    "?",
    "¿",
    "‽",
    ".",
    "·",
    "⁕",
    "⁖",
    "⁘",
    "⁙",
    "⁚",
    "⁛",
    "⁜",
    "⁝",
    "⁞",
    "'‘’‚‛",
    "‹",
    "›",
    "\"“”„‟",
    "«",
    "»",
    "(",
    ")",
    "[",
    "]",
    "{",
    "}",
    "⁅",
    "⁆",
    "‖",
    "§",
    "¶",
    "⁋",
    "@",
    "*",
    "⁎",
    "⁑",
    "/",
    "\\",
    "&",
    "⁊",
    "#",
    "%",
    "‰",
    "‱",
    "†",
    "‡",
    "•",
    "‣",
    "‧",
    "⁃",
    "⁌",
    "⁍",
    "′",
    "‵",
    "‸",
    "※",
    "‿",
    "⁔",
    "⁀",
    "⁐",
    "⁁",
    "⁂",
    "`",
    "´",
    "^",
    "¯",
    "¨",
    "¸",
    "°",
    "©",
    "®",
    "←",
    "→",
    "↔",
    "⇒",
    "+",
    "±",
    "÷",
    "×",
    "<",
    "=",
    "≠",
    ">",
    "¬",
    "|",
    "¦",
    "~",
];

/// Currency signs, which come behind all other marks.
const COLLATOR_CURRENCIES: &str = "¤¢$£¥₩€";

/// Letters that `Intl.Collator('en', { sensitivity: 'base' })` takes for another letter.
const ACCENTED_LETTERS: [(char, &str); 53] = [
    ('a', "ªàáâãäåāăąǎǟǡǻȁȃȧ"),
    ('c', "çćĉċč"),
    ('d', "ðďđ"),
    ('e', "èéêëēĕėęěȅȇȩ"),
    ('g', "ĝğġģǧǵ"),
    ('h', "ĥħȟ"),
    ('i', "ìíîïĩīĭįǐȉȋİ"),
    ('j', "ĵǰ"),
    ('k', "ķǩ"),
    ('l', "ĺļľŀł"),
    ('n', "ñńņňǹ"),
    ('o', "ºòóôõöøōŏőơǒǫǭǿȍȏȫȭȯȱ"),
    ('r', "ŕŗřȑȓ"),
    ('s', "śŝşšſș"),
    ('t', "ţťț"),
    ('u', "ùúûüũūŭůűųưǔǖǘǚǜȕȗ"),
    ('w', "ŵ"),
    ('y', "ýÿŷȳ"),
    ('z', "źżž"),
    ('α', "ά"),
    ('ε', "έ"),
    ('η', "ή"),
    ('ι', "ίϊΐ"),
    ('ο', "ό"),
    ('σ', "ς"),
    ('υ', "ύϋΰ"),
    ('ω', "ώ"),
    ('е', "ё"),
    ('あ', "ぁ"),
    ('い', "ぃ"),
    ('う', "ぅゔ"),
    ('え', "ぇ"),
    ('お', "ぉ"),
    ('か', "が"),
    ('き', "ぎ"),
    ('く', "ぐ"),
    ('け', "げ"),
    ('こ', "ご"),
    ('さ', "ざ"),
    ('し', "じ"),
    ('す', "ず"),
    ('せ', "ぜ"),
    ('そ', "ぞ"),
    ('た', "だ"),
    ('ち', "ぢ"),
    ('つ', "っづ"),
    ('て', "で"),
    ('と', "ど"),
    ('は', "ばぱ"),
    ('ひ', "びぴ"),
    ('ふ', "ぶぷ"),
    ('へ', "べぺ"),
    ('ほ', "ぼぽ"),
];

/// One letter, mark or number of a string, as far as a base-sensitivity collator tells them apart.
///
/// The order of the variants is the order of the collator.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Weight<'s> {
    /// Whitespace, punctuation and symbols.
    Mark(u32),
    /// A run of digits without leading zeros, which compares by its value.
    Number(usize, &'s str),
    Letter(u64),
}

/// Whether the collator skips a character: controls, accents and invisible characters.
fn is_ignorable(char: char) -> bool {
    matches!(char, '\0'..='\u{8}' | '\u{e}'..='\u{1f}' | '\u{7f}'..='\u{84}' | '\u{86}'..='\u{9f}')
        || matches!(
            char,
            '\u{ad}'
                | '\u{300}'..='\u{36f}'
                | '\u{1ab0}'..='\u{1aff}'
                | '\u{1dc0}'..='\u{1dff}'
                | '\u{200b}'..='\u{200f}'
                | '\u{20d0}'..='\u{20ff}'
                | '\u{2060}'..='\u{2064}'
                | '\u{fe00}'..='\u{fe0f}'
                | '\u{fe20}'..='\u{fe2f}'
                | '\u{feff}'
        )
}

/// Weights of a letter. Ligatures such as `æ` count as two letters.
fn letter_weights(char: char) -> [Option<u64>; 2] {
    let weight = |letter: char| u64::from(letter) << 24;
    // Full-width forms count as ASCII, and katakana as hiragana
    let char = match char {
        '\u{ff21}'..='\u{ff3a}' | '\u{ff41}'..='\u{ff5a}' => {
            char::from_u32(u32::from(char) - 0xfee0).unwrap_or(char)
        }
        '\u{30a1}'..='\u{30f6}' => char::from_u32(u32::from(char) - 0x60).unwrap_or(char),
        _ => char,
    };
    let lower = char.to_lowercase().next().unwrap_or(char);
    let pair = |first: char, second: char| [Some(weight(first)), Some(weight(second))];
    match lower {
        'ß' => pair('s', 's'),
        'æ' => pair('a', 'e'),
        'œ' => pair('o', 'e'),
        'ĳ' => pair('i', 'j'),
        // Letters of their own that sort right behind a Latin letter
        'ı' => [Some(weight('i') + 1), None],
        'ŋ' => [Some(weight('n') + 1), None],
        'ŧ' => [Some(weight('t') + 1), None],
        'þ' => [Some(weight('z') + 1), None],
        // Korean syllables come before the kana
        '\u{ac00}'..='\u{d7a3}' => [Some(weight('\u{303f}') + u64::from(lower)), None],
        // Han ideographs come after every other script
        '\u{2e80}'..='\u{9fff}' if !matches!(lower, '\u{3000}'..='\u{33ff}') => {
            [Some(weight('\u{10ffff}') + u64::from(lower)), None]
        }
        _ if lower.is_ascii() => [Some(weight(lower)), None],
        _ => {
            let base = ACCENTED_LETTERS
                .iter()
                .find(|(_, accented)| accented.contains(lower))
                .map_or(lower, |(base, _)| *base);
            [Some(weight(base)), None]
        }
    }
}

/// Weight of whitespace, punctuation or a symbol.
fn mark_weight(char: char) -> u32 {
    #[expect(clippy::cast_possible_truncation, reason = "the table is short")]
    if let Some(rank) = COLLATOR_MARKS.iter().position(|equal| equal.contains(char)) {
        return rank as u32;
    }
    #[expect(clippy::cast_possible_truncation, reason = "the string is short")]
    if let Some(rank) = COLLATOR_CURRENCIES.find(char) {
        return 0x0080_0000 + rank as u32;
    }
    0x1000 + u32::from(char)
}

/// Punctuation that stands for several characters of simpler punctuation.
fn expansion(char: char) -> Option<&'static str> {
    Some(match char {
        '․' => ".",
        '‥' => "..",
        '…' => "...",
        '‼' => "!!",
        '⁇' => "??",
        '⁈' => "?!",
        '⁉' => "!?",
        '″' => "′′",
        '‴' => "′′′",
        '⁗' => "′′′′",
        '‶' => "‵‵",
        '‷' => "‵‵‵",
        _ => return None,
    })
}

/// Splits a string into the weights that the collator compares.
fn weights(text: &str) -> impl Iterator<Item = Weight<'_>> {
    let mut rest = text;
    // Characters that an expansion or a ligature still has to give
    let mut expanded: &str = "";
    let mut second = None;
    std::iter::from_fn(move || {
        if let Some(weight) = second.take() {
            return Some(Weight::Letter(weight));
        }
        loop {
            let char = if let Some(char) = expanded.chars().next() {
                expanded = &expanded[char.len_utf8()..];
                char
            } else {
                let char = rest.chars().next()?;
                if char.is_ascii_digit() {
                    let length = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
                    let digits = rest[..length].trim_start_matches('0');
                    rest = &rest[length..];
                    return Some(Weight::Number(digits.len(), digits));
                }
                // A full-width digit counts as a number of its own
                if matches!(char, '\u{ff10}'..='\u{ff19}') {
                    rest = &rest[char.len_utf8()..];
                    let value = (u32::from(char) - 0xff10) as usize;
                    let digits = if value == 0 { "" } else { &"123456789"[value - 1..value] };
                    return Some(Weight::Number(digits.len(), digits));
                }
                rest = &rest[char.len_utf8()..];
                if let Some(text) = expansion(char) {
                    expanded = text;
                    continue;
                }
                char
            };
            if is_ignorable(char) {
                continue;
            }
            // A space of any width counts as a space
            let char =
                if matches!(char, '\u{2000}'..='\u{200a}' | '\u{3000}') { ' ' } else { char };
            // Most names are ASCII letters, which need no search in the tables
            if !char.is_ascii_alphabetic() && (!char.is_alphanumeric() || char.is_ascii()) {
                return Some(Weight::Mark(mark_weight(char)));
            }
            let [first, next] = letter_weights(char);
            second = next;
            return first.map(Weight::Letter);
        }
    })
}

/// Compares two strings as JavaScript's `<` does, by UTF-16 units.
pub fn compare_code_units(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// Compares like `new Intl.Collator('en', { numeric: true, sensitivity: 'base' }).compare`.
///
/// Rules that sort by name call it. It follows the Unicode collation order for ASCII, the Latin
/// letters, accented Greek and kana, and common punctuation and symbols. Everything else goes by code
/// point, because no ICU collator is among the dependencies.
///
/// # Examples
///
/// `a10` comes after `A9`, and `_a` before `1` before `a`.
pub fn compare_base_numeric(a: &str, b: &str) -> Ordering {
    weights(a).cmp(weights(b))
}

/// How the key of a class or type member is written, as typescript-eslint's `MemberNameType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemberNameType {
    Private,
    /// A literal key. Its name takes quotes if it is no identifier.
    Literal,
    Normal,
    Expression,
}

/// Name of a member key, without quotes or `#`. Any other computed key stands as written.
///
/// Rules that compare member names call it. ESTree does not tell `[a]` from `a`, so both are `a`.
pub fn member_name<'a>(
    key: &PropertyKey<'a>,
    ctx: &LintContext<'a>,
) -> (Cow<'a, str>, MemberNameType) {
    use MemberNameType::{Expression as Computed, Literal, Normal, Private};
    match key {
        PropertyKey::StaticIdentifier(name) => (Cow::Borrowed(name.name.as_str()), Normal),
        PropertyKey::PrivateIdentifier(name) => (Cow::Borrowed(name.name.as_str()), Private),
        PropertyKey::StaticStringLiteral(literal) => (js_string(literal.value), Literal),
        PropertyKey::StaticNumericLiteral(literal) => {
            (Cow::Owned(literal.value.to_js_string()), Literal)
        }
        PropertyKey::StaticBigIntLiteral(literal) => {
            (Cow::Borrowed(literal.value.as_str()), Literal)
        }
        _ => {
            let expression = key.to_expression().without_parentheses();
            if let Expression::Identifier(id) = expression {
                return (Cow::Borrowed(id.name.as_str()), Normal);
            }
            match literal_value(expression) {
                // ESTree calls a template no literal
                Some(value) if !matches!(expression, Expression::TemplateLiteral(_)) => {
                    (value, Literal)
                }
                _ => (Cow::Borrowed(ctx.source_range(expression.span())), Computed),
            }
        }
    }
}

/// A string of the source as Rust text. A lone surrogate becomes U+FFFD.
pub fn js_string(value: JSStr<'_>) -> Cow<'_, str> {
    value.as_str().map_or_else(|| Cow::Owned(value.display().to_string()), Cow::Borrowed)
}

/// String that typescript-eslint's `getStaticStringValue` reads from a literal or a plain template.
pub fn literal_value<'a>(expression: &Expression<'a>) -> Option<Cow<'a, str>> {
    Some(match expression {
        Expression::StringLiteral(literal) => js_string(literal.value),
        Expression::NumericLiteral(literal) => Cow::Owned(literal.value.to_js_string()),
        Expression::BigIntLiteral(literal) => Cow::Borrowed(literal.value.as_str()),
        Expression::BooleanLiteral(literal) => {
            Cow::Borrowed(if literal.value { "true" } else { "false" })
        }
        Expression::NullLiteral(_) => Cow::Borrowed("null"),
        Expression::RegExpLiteral(literal) => Cow::Borrowed(literal.raw?.as_str()),
        Expression::TemplateLiteral(template) => js_string(template.single_quasi()?),
        _ => return None,
    })
}

/// Name of a member the way typescript-eslint's `getStaticMemberAccessValue` reads a key.
///
/// Unlike [`member_name`], `[a]` is the value of the constant `a`, and `None` if that is unknown.
pub fn static_member_value<'a>(key: &'a PropertyKey<'a>, ctx: &LintContext<'a>) -> Option<String> {
    match key {
        PropertyKey::StaticIdentifier(name) => Some(name.name.to_string()),
        PropertyKey::PrivateIdentifier(name) => Some(name.name.to_string()),
        PropertyKey::StaticStringLiteral(literal) => Some(js_string(literal.value).into_owned()),
        PropertyKey::StaticNumericLiteral(literal) => Some(literal.value.to_js_string()),
        PropertyKey::StaticBigIntLiteral(literal) => Some(literal.value.to_string()),
        key => {
            let value = static_value(key.to_expression(), ctx)?;
            // A symbol has no text of its own here, so its path stands for it
            Some(to_string(&value).unwrap_or_else(|| format!("\0{value:?}")))
        }
    }
}

/// Whether typescript-eslint's `requiresQuoting` finds that a name is no identifier.
pub fn requires_quoting(name: &str) -> bool {
    // The original looks at UTF-16 units, so no character beyond them is part of a name
    let is_in_units = |char: char| char <= '\u{ffff}';
    let mut chars = name.chars();
    !chars.next().is_some_and(|first| is_identifier_start(first) && is_in_units(first))
        || !chars.all(|char| is_identifier_part(char) && is_in_units(char))
}

/// Whether something writes to a node, as typescript-eslint's `isAssignee` decides.
///
/// @param `node` - An expression, such as a member expression.
pub fn is_assignee(node: NodeId, ctx: &LintContext) -> bool {
    let span = ctx.nodes().get_node(node).span();
    let parent = estree_nodes::parent(node, ctx);
    // A node right below one of these is the target, unless it is in the value
    let is_outside = |value: Span| !value.contains_inclusive(span);
    match parent.kind() {
        AstKind::AssignmentExpression(assignment) => is_outside(assignment.right.span()),
        AstKind::UnaryExpression(unary) => unary.operator == UnaryOperator::Delete,
        AstKind::UpdateExpression(_)
        | AstKind::ArrayAssignmentTarget(_)
        | AstKind::AssignmentTargetRest(_) => true,
        AstKind::AssignmentTargetWithDefault(target) => is_outside(target.init.span()),
        AstKind::ForInStatement(statement) => is_outside(statement.right.span()),
        AstKind::ForOfStatement(statement) => is_outside(statement.right.span()),
        // The property of a pattern is written to if the pattern is
        AstKind::AssignmentTargetPropertyProperty(property) => {
            is_outside(property.name.span())
                && is_assignee(estree_nodes::parent(parent.id(), ctx).id(), ctx)
        }
        AstKind::ChainExpression(_)
        | AstKind::TSNonNullExpression(_)
        | AstKind::TSAsExpression(_)
        | AstKind::TSTypeAssertion(_)
        | AstKind::TSSatisfiesExpression(_) => is_assignee(parent.id(), ctx),
        _ => false,
    }
}
