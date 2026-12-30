//! Helpers that the `typescript` rules of this half of the plugin share.

use std::{borrow::Cow, cmp::Ordering};

use cow_utils::CowUtils;
use oxc_ast::{
    AstKind,
    ast::{
        AccessorProperty, AssignmentTarget, BindingPattern, ClassElement, Declaration,
        ExportDefaultDeclarationKind, Expression, Function, FunctionType, MethodDefinitionKind,
        MethodDefinitionType, ObjectMethodKind, PropertyDefinitionType, PropertyKey, Statement,
        TSType, TSTypeName,
    },
};
use oxc_parser::{Kind, Token};
use oxc_semantic::{AstNode, NodeId};
use oxc_span::{GetSpan, Span};
use oxc_syntax::{
    identifier::{is_identifier_part, is_identifier_start},
    number::ToJsString,
    operator::UnaryOperator,
};

use crate::{
    context::LintContext,
    eslint_parity::{source_code::is_whitespace, utils::js_text::js_text},
    fixer::{RuleFix, RuleFixer},
};

use super::{
    estree_nodes::{self, is_expression},
    static_value::{static_value, static_value_without_scope, to_string},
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
        PropertyKey::StaticStringLiteral(literal) => (js_text(literal.value), Literal),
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

/// String that typescript-eslint's `getStaticStringValue` reads from a literal or a plain template.
pub fn literal_value<'a>(expression: &Expression<'a>) -> Option<Cow<'a, str>> {
    Some(match expression {
        Expression::StringLiteral(literal) => js_text(literal.value),
        Expression::NumericLiteral(literal) => Cow::Owned(literal.value.to_js_string()),
        Expression::BigIntLiteral(literal) => Cow::Borrowed(literal.value.as_str()),
        Expression::BooleanLiteral(literal) => {
            Cow::Borrowed(if literal.value { "true" } else { "false" })
        }
        Expression::NullLiteral(_) => Cow::Borrowed("null"),
        Expression::RegExpLiteral(literal) => Cow::Borrowed(literal.raw?.as_str()),
        Expression::TemplateLiteral(template) => js_text(template.single_quasi()?),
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
        PropertyKey::StaticStringLiteral(literal) => Some(js_text(literal.value).into_owned()),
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

/// typescript-eslint's `getNameFromMember`: the name of a key as messages show it.
///
/// A private name keeps its `#`, and a literal that is no identifier gets quotes. Such a literal
/// stays apart from the other kinds, one that is an identifier counts as that identifier.
pub fn name_from_member<'a>(
    key: &PropertyKey<'a>,
    ctx: &LintContext<'a>,
) -> (Cow<'a, str>, MemberNameType) {
    let (name, name_type) = member_name(key, ctx);
    match name_type {
        MemberNameType::Private => (Cow::Owned(format!("#{name}")), name_type),
        MemberNameType::Literal if !requires_quoting(&name) => (name, MemberNameType::Normal),
        MemberNameType::Literal => (Cow::Owned(format!("\"{name}\"")), name_type),
        MemberNameType::Normal | MemberNameType::Expression => (name, name_type),
    }
}

/// Where a report about a function points, as typescript-eslint's `getFunctionHeadLoc` decides.
///
/// Rules that name a whole function call it. The rule has to declare `tokens`.
///
/// @param `node` - A function or an arrow function.
pub fn function_head_loc(node: &AstNode, ctx: &LintContext) -> Span {
    let source_code = ctx.source_code();
    let is_paren = |token: &Token| token.kind() == Kind::LParen;
    // The `(` of the parameters, or the only parameter of an arrow function without one
    let opening_paren = || match node.kind() {
        AstKind::ArrowFunctionExpression(arrow) if arrow.params.parameters_count() == 1 => {
            let param = arrow.params.items.first().map_or_else(
                || arrow.params.rest.as_ref().map(|rest| rest.span),
                |param| Some(param.span),
            );
            let first = param.and_then(|param| source_code.first_token(param));
            first.map_or(node.span().start, |first| match source_code.token_before(first.start()) {
                Some(before) if is_paren(before) => before.start(),
                _ => first.start(),
            })
        }
        kind => {
            let from = match kind {
                AstKind::Function(function) => {
                    function.id.as_ref().map_or(function.span.start, |id| id.span.end)
                }
                _ => node.span().start,
            };
            source_code.find_token_after(from, is_paren).map_or(node.span().start, Token::start)
        }
    };

    let parent = estree_nodes::parent(node.id(), ctx);
    let member = match parent.kind() {
        // ESTree has no other node for the method of an object literal
        AstKind::ObjectProperty(property) => Some((property.span, None)),
        AstKind::ObjectMethodProperty(method) => Some((method.span, None)),
        AstKind::BindingProperty(property) => Some((property.span, None)),
        AstKind::AssignmentTargetPropertyProperty(property) => Some((property.span, None)),
        AstKind::MethodDefinition(method) => Some((method.span, method.decorators.last())),
        AstKind::PropertyDefinition(property) => Some((property.span, property.decorators.last())),
        _ => None,
    };
    if let Some((span, decorator)) = member {
        // Decorators are part of the member, but not of its head
        let start = decorator
            .and_then(|decorator| source_code.token_after(decorator.span.end))
            .map_or(span.start, Token::start);
        return Span::new(start, opening_paren());
    }
    if let AstKind::ArrowFunctionExpression(arrow) = node.kind() {
        return source_code
            .token_before_of(arrow.body.span().start, Kind::Arrow)
            .map_or(arrow.span, Token::span);
    }
    Span::new(node.span().start, opening_paren())
}

/// Words that `getFunctionNameWithKind` of `eslint-utils` uses for a function, such as
/// `static async method 'a'`.
///
/// ESLint's own `astUtils` version differs, see [`super::ast_utils::get_function_name_with_kind`].
pub fn eslint_utils_function_name(node: &AstNode, ctx: &LintContext) -> String {
    let parent = estree_nodes::parent(node.id(), ctx).kind();
    let (is_async, is_generator, id, is_arrow) = match node.kind() {
        AstKind::Function(function) => {
            (function.r#async, function.generator, function.id.as_ref(), false)
        }
        AstKind::ArrowFunctionExpression(arrow) => (arrow.r#async, false, None, true),
        _ => (false, false, None, false),
    };
    let is_value = |value: &Expression| is_expression(value, node.id());
    let mut words = Vec::new();
    // Key of the member that the function is the value of, with the words before its name
    let (key, is_class_member, kind) = match parent {
        AstKind::MethodDefinition(method) if method.value.node_id.get() == node.id() => {
            let kind = match method.kind {
                MethodDefinitionKind::Constructor => return "constructor".to_string(),
                MethodDefinitionKind::Get => "getter",
                MethodDefinitionKind::Set => "setter",
                MethodDefinitionKind::Method => "method",
            };
            (Some((&method.key, method.r#static)), true, kind)
        }
        AstKind::PropertyDefinition(property) if property.value.as_ref().is_some_and(is_value) => {
            (Some((&property.key, property.r#static)), true, "method")
        }
        AstKind::ObjectProperty(property) if is_value(&property.value) => {
            (Some((&property.key, false)), false, "method")
        }
        _ => (None, false, "function"),
    };
    if let Some((key, is_static)) = key
        && is_class_member
    {
        if is_static {
            words.push("static".to_string());
        }
        if matches!(key, PropertyKey::PrivateIdentifier(_)) {
            words.push("private".to_string());
        }
    }
    if is_async {
        words.push("async".to_string());
    }
    if is_generator {
        words.push("generator".to_string());
    }
    if key.is_none() && is_arrow {
        words.push("arrow".to_string());
    }
    words.push(kind.to_string());
    let name = match key {
        Some((PropertyKey::PrivateIdentifier(name), _)) => Some(format!("#{}", name.name)),
        Some((key, _)) => {
            let name = match key {
                PropertyKey::StaticIdentifier(name) => Some(Cow::Borrowed(name.name.as_str())),
                PropertyKey::StaticStringLiteral(literal) => Some(js_text(literal.value)),
                PropertyKey::StaticNumericLiteral(literal) => {
                    Some(Cow::Owned(literal.value.to_js_string()))
                }
                PropertyKey::StaticBigIntLiteral(literal) => {
                    Some(Cow::Borrowed(literal.value.as_str()))
                }
                // `String()` of what `getStaticValue` finds without a scope
                key => key
                    .as_expression()
                    .and_then(|key| static_value_without_scope(key, ctx))
                    .and_then(|value| to_string(&value))
                    .map(Cow::Owned),
            };
            name.filter(|name| !name.is_empty()).map(|name| format!("'{name}'"))
        }
        None => id.map(|id| format!("'{}'", id.name)).or_else(|| match parent {
            AstKind::VariableDeclarator(declarator) => match &declarator.id {
                BindingPattern::BindingIdentifier(id) => Some(format!("'{}'", id.name)),
                _ => None,
            },
            AstKind::ExportDefaultDeclaration(_) => Some("'default'".to_string()),
            _ => None,
        }),
    };
    words.extend(name);
    words.join(" ")
}

/// Arguments of all `return` statements of a body, which may hide in blocks and loops.
pub fn collect_returns<'a, 'b>(
    body: &'b [Statement<'a>],
    returns: &mut Vec<Option<&'b Expression<'a>>>,
) {
    for statement in body {
        collect_returns_of(statement, returns);
    }
}

/// Collects the returns inside one statement, for [`collect_returns`].
fn collect_returns_of<'a, 'b>(
    statement: &'b Statement<'a>,
    returns: &mut Vec<Option<&'b Expression<'a>>>,
) {
    match statement {
        Statement::ReturnStatement(statement) => returns.push(statement.argument.as_ref()),
        Statement::BlockStatement(block) => collect_returns(&block.body, returns),
        Statement::SwitchStatement(switch) => {
            for case in &switch.cases {
                collect_returns(&case.consequent, returns);
            }
        }
        Statement::IfStatement(statement) => {
            collect_returns_of(&statement.consequent, returns);
            if let Some(alternate) = &statement.alternate {
                collect_returns_of(alternate, returns);
            }
        }
        Statement::WhileStatement(statement) => collect_returns_of(&statement.body, returns),
        Statement::DoWhileStatement(statement) => collect_returns_of(&statement.body, returns),
        Statement::ForStatement(statement) => collect_returns_of(&statement.body, returns),
        Statement::ForInStatement(statement) => collect_returns_of(&statement.body, returns),
        Statement::ForOfStatement(statement) => collect_returns_of(&statement.body, returns),
        Statement::WithStatement(statement) => collect_returns_of(&statement.body, returns),
        Statement::LabeledStatement(statement) => collect_returns_of(&statement.body, returns),
        Statement::TryStatement(statement) => {
            collect_returns(&statement.block.body, returns);
            if let Some(handler) = &statement.handler {
                collect_returns(&handler.body.body, returns);
            }
            if let Some(finalizer) = &statement.finalizer {
                collect_returns(&finalizer.body, returns);
            }
        }
        _ => {}
    }
}

/// Whether an expression, without its parentheses, is a function.
pub fn is_function_expression(expression: &Expression) -> bool {
    matches!(
        expression.without_parentheses(),
        Expression::FunctionExpression(_) | Expression::ArrowFunctionExpression(_)
    )
}

/// typescript-eslint's `doesImmediatelyReturnFunctionExpression`: a function that only hands on
/// another function.
///
/// @param `node` - A function or an arrow function.
pub fn immediately_returns_function(node: &AstNode) -> bool {
    let mut returns = Vec::new();
    match node.kind() {
        AstKind::ArrowFunctionExpression(arrow) => {
            if arrow.body.as_expression().is_some_and(is_function_expression) {
                return true;
            }
            if let Some(body) = arrow.body.as_function_body() {
                collect_returns(&body.statements, &mut returns);
            }
        }
        AstKind::Function(function) => {
            if let Some(body) = &function.body {
                collect_returns(&body.statements, &mut returns);
            }
        }
        _ => {}
    }
    !returns.is_empty()
        && returns.iter().all(|argument| argument.is_some_and(is_function_expression))
}

/// Whether a type assertion is `as const` or `<const>`.
pub fn is_const_assertion(expression: &Expression) -> bool {
    let annotation = match expression.without_parentheses() {
        Expression::TSAsExpression(assertion) => &assertion.type_annotation,
        Expression::TSTypeAssertion(assertion) => &assertion.type_annotation,
        _ => return false,
    };
    matches!(
        annotation.without_parenthesized(),
        TSType::TSTypeReference(reference) if matches!(
            &reference.type_name,
            TSTypeName::IdentifierReference(name) if name.name == "const"
        )
    )
}

/// Whether the node around gives a function its type, typescript-eslint's `isTypedParent`.
///
/// @param `callee` - The function, which is not typed as the callee of its own call.
fn is_typed_parent(parent: &AstNode, callee: Option<NodeId>) -> bool {
    match parent.kind() {
        AstKind::TSAsExpression(_)
        | AstKind::TSTypeAssertion(_)
        | AstKind::JSXExpressionContainer(_)
        | AstKind::JSXSpreadAttribute(_) => true,
        AstKind::VariableDeclarator(declarator) => declarator.type_annotation.is_some(),
        AstKind::FormalParameter(parameter) => {
            parameter.type_annotation.is_some() && parameter.initializer.is_some()
        }
        AstKind::PropertyDefinition(property) => {
            property.r#type == PropertyDefinitionType::PropertyDefinition
                && property.type_annotation.is_some()
        }
        AstKind::CallExpression(call) => {
            callee != Some(call.callee.without_parentheses().node_id())
        }
        // `[(a as Fn) = () => 1] = []`: the original counts the type of the assertion as that of the
        // parameter
        AstKind::AssignmentTargetWithDefault(target) => matches!(
            target.binding,
            AssignmentTarget::TSAsExpression(_)
                | AssignmentTarget::TSTypeAssertion(_)
                | AssignmentTarget::TSSatisfiesExpression(_)
        ),
        _ => false,
    }
}

/// Whether a function sits in an object literal that has a type, at any depth.
fn is_property_of_typed_object(node: &AstNode, ctx: &LintContext) -> bool {
    if !matches!(node.kind(), AstKind::ObjectProperty(_) | AstKind::ObjectMethodProperty(_)) {
        return false;
    }
    let object = ctx.nodes().parent_node(node.id());
    if !matches!(object.kind(), AstKind::ObjectExpression(_)) {
        return false;
    }
    let around = estree_nodes::parent(object.id(), ctx);
    is_typed_parent(around, None) || is_property_of_typed_object(around, ctx)
}

/// typescript-eslint's `isTypedFunctionExpression`: the code around the function types it.
pub fn is_typed_function_expression(node: &AstNode, ctx: &LintContext) -> bool {
    let parent = estree_nodes::parent(node.id(), ctx);
    is_typed_parent(parent, Some(node.id()))
        || is_property_of_typed_object(parent, ctx)
        || matches!(parent.kind(), AstKind::NewExpression(_))
}

/// Whether an arrow function returns nothing but `… as const`, maybe with `satisfies`.
pub fn returns_const_assertion(node: &AstNode) -> bool {
    let AstKind::ArrowFunctionExpression(arrow) = node.kind() else { return false };
    let Some(mut body) = arrow.body.as_expression() else { return false };
    while let Expression::TSSatisfiesExpression(satisfies) = body.without_parentheses() {
        body = &satisfies.expression;
    }
    is_const_assertion(body)
}

/// The end of typescript-eslint's `checkFunctionReturnType`: whether a function needs no return
/// type.
pub fn is_valid_function_return_type(
    node: &AstNode,
    allow_higher_order: bool,
    ctx: &LintContext,
) -> bool {
    if allow_higher_order && immediately_returns_function(node) {
        return true;
    }
    let has_return_type = match node.kind() {
        AstKind::ArrowFunctionExpression(arrow) => arrow.return_type.is_some(),
        AstKind::Function(function) => function.return_type.is_some(),
        _ => false,
    };
    has_return_type
        || match estree_nodes::parent(node.id(), ctx).kind() {
            AstKind::MethodDefinition(method) => {
                matches!(method.kind, MethodDefinitionKind::Constructor | MethodDefinitionKind::Set)
            }
            AstKind::ObjectMethodProperty(method) => method.kind == ObjectMethodKind::Set,
            _ => false,
        }
}

/// typescript-eslint's `ancestorHasReturnType`: whether a returned function takes its type from a
/// function around it.
pub fn ancestor_has_return_type(node: &AstNode, ctx: &LintContext) -> bool {
    let parent = estree_nodes::parent(node.id(), ctx);
    // The original takes the value of a property, which is the function itself
    let mut ancestor = match parent.kind() {
        AstKind::ObjectProperty(property) => {
            ctx.nodes().get_node(property.value.without_parentheses().node_id())
        }
        AstKind::ObjectMethodProperty(method) => ctx.nodes().get_node(method.value.node_id.get()),
        _ => parent,
    };
    match ancestor.kind() {
        AstKind::ReturnStatement(_) => {}
        AstKind::ArrowFunctionExpression(arrow) if arrow.body.as_expression().is_some() => {}
        _ => return false,
    }
    loop {
        match ancestor.kind() {
            AstKind::ArrowFunctionExpression(arrow) => {
                if arrow.return_type.is_some() {
                    return true;
                }
            }
            AstKind::Function(function) => {
                // Only functions with a body are functions in ESTree
                if function.body.is_some() && function.return_type.is_some() {
                    return true;
                }
            }
            AstKind::VariableDeclarator(declarator) => return declarator.type_annotation.is_some(),
            AstKind::PropertyDefinition(property)
                if property.r#type == PropertyDefinitionType::PropertyDefinition =>
            {
                return property.type_annotation.is_some();
            }
            AstKind::ExpressionStatement(_) | AstKind::Program(_) => return false,
            _ => {}
        }
        ancestor = ctx.nodes().parent_node(ancestor.id());
    }
}

/// Statements of a node that holds a list of them.
fn statements_of(block: AstKind<'_>) -> Option<&[Statement<'_>]> {
    match block {
        AstKind::Program(program) => Some(&program.body),
        AstKind::TSModuleBlock(block) => Some(&block.body),
        AstKind::BlockStatement(block) => Some(&block.body),
        AstKind::FunctionBody(body) => Some(&body.statements),
        _ => None,
    }
}

/// Whether a function or a method has overload signatures beside it.
///
/// @param `node` - A `FunctionDeclaration` or a `MethodDefinition`.
pub fn has_overload_signatures<'a>(node: &AstNode<'a>, ctx: &LintContext<'a>) -> bool {
    let parent = estree_nodes::parent(node.id(), ctx);
    let is_signature = |function: &Function| function.r#type == FunctionType::TSDeclareFunction;
    let has_name = |function: &Function, name: &str| {
        is_signature(function) && function.id.as_ref().is_some_and(|id| id.name == name)
    };
    match node.kind() {
        AstKind::MethodDefinition(method) => {
            let AstKind::ClassBody(body) = parent.kind() else { return false };
            let name = static_member_value(&method.key, ctx);
            body.body.iter().any(|element| {
                matches!(
                    element,
                    ClassElement::MethodDefinition(other)
                        if other.r#type == MethodDefinitionType::MethodDefinition
                            && other.value.body.is_none()
                            && static_member_value(&other.key, ctx) == name
                )
            })
        }
        AstKind::Function(function) => match parent.kind() {
            AstKind::ExportDefaultDeclaration(_) => {
                statements_of(ctx.nodes().parent_kind(parent.id())).is_some_and(|body| {
                    body.iter().any(|statement| {
                        matches!(
                            statement,
                            Statement::ExportDefaultDeclaration(export) if matches!(
                                &export.declaration,
                                ExportDefaultDeclarationKind::FunctionDeclaration(other)
                                    if is_signature(other)
                            )
                        )
                    })
                })
            }
            AstKind::ExportDeclaration(_) => {
                let Some(id) = &function.id else { return false };
                statements_of(ctx.nodes().parent_kind(parent.id())).is_some_and(|body| {
                    body.iter().any(|statement| {
                        matches!(
                            statement,
                            Statement::ExportDeclaration(export) if matches!(
                                &export.declaration,
                                Declaration::FunctionDeclaration(other)
                                    if has_name(other, &id.name)
                            )
                        )
                    })
                })
            }
            _ => {
                let Some(id) = &function.id else { return false };
                statements_of(parent.kind()).is_some_and(|body| {
                    body.iter().any(|statement| {
                        matches!(
                            statement,
                            Statement::FunctionDeclaration(other) if has_name(other, &id.name)
                        )
                    })
                })
            }
        },
        _ => false,
    }
}

/// typescript-eslint's `isDefinitionFile`: `.d.ts`, `.d.cts`, `.d.mts` and `.d.css.ts`.
pub fn is_definition_file(ctx: &LintContext) -> bool {
    let file_name = ctx
        .file_path()
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .cow_to_lowercase();
    file_name.rsplit_once('.').is_some_and(|(stem, extension)| {
        let is_after_d = stem.rsplit_once('.').is_some_and(|(_, last)| last == "d");
        is_after_d && matches!(extension, "cts" | "mts" | "ts")
            || extension == "ts" && stem.contains(".d.")
    })
}

/// Puts several edits of one fix together, as ESLint's `mergeFixes` does.
///
/// Edits at one place keep their order. Rules whose original yields many edits call it.
///
/// @param `edits` - Ranges that do not overlap, each with its new text.
pub fn merge_fixes<'a>(
    fixer: RuleFixer<'_, 'a>,
    mut edits: Vec<(Span, String)>,
    ctx: &LintContext<'a>,
) -> RuleFix {
    edits.sort_by_key(|(span, _)| (span.start, span.end));
    let Some(&(first, _)) = edits.first() else { return fixer.noop() };
    let mut text = String::new();
    let mut end = first.start;
    for (span, edit) in edits {
        text.push_str(ctx.source_range(Span::new(end, span.start)));
        text.push_str(&edit);
        end = span.end;
    }
    fixer.replace(Span::new(first.start, end), text)
}

/// Whether an `accessor` member is written with `?`, which Oxc's node does not keep.
///
/// ESTree has `optional` on it, so `member-ordering` and `consistent-generic-constructors` call it.
pub fn is_optional_accessor(property: &AccessorProperty, ctx: &LintContext) -> bool {
    let range = property.key.span().end as usize..property.span.end as usize;
    let mut rest = &ctx.source_text()[range];
    loop {
        // The `)` and `]` around a computed key stand in front of the `?`
        rest = rest.trim_start_matches(|c| is_whitespace(c) || c == ']' || c == ')');
        if let Some(comment) = rest.strip_prefix("/*") {
            rest = comment.split_once("*/").map_or("", |(_, after)| after);
        } else if let Some(comment) = rest.strip_prefix("//") {
            let end_of_line = ['\n', '\r', '\u{2028}', '\u{2029}'];
            rest = comment.split_once(end_of_line).map_or("", |(_, after)| after);
        } else {
            return rest.starts_with('?');
        }
    }
}
