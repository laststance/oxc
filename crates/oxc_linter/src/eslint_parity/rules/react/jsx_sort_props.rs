use std::cmp::Ordering;

use cow_utils::CowUtils;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;

use oxc_ast::{
    AstKind,
    ast::{JSXAttribute, JSXAttributeItem, JSXAttributeName},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{SourceCode, utils::react_jsx::is_after_in_utf16},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct JsxSortProps(Box<Config>);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Multiline {
    #[default]
    Ignore,
    First,
    Last,
}

/// `true` for the reserved props of React, or a list of the ones that go first.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
enum ReservedFirst {
    Enabled(bool),
    Names(#[schemars(with = "Vec<String>")] Vec<Value>),
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Config {
    /// Props that start with `on` and a capital go last.
    callbacks_last: bool,
    /// Props without a value go first.
    shorthand_first: bool,
    /// Props without a value go last.
    shorthand_last: bool,
    /// Where props over several lines go.
    multiline: Multiline,
    /// Compare names without regard to case.
    ignore_case: bool,
    /// Do not require alphabetical order within a group.
    no_sort_alphabetically: bool,
    /// Put `children`, `dangerouslySetInnerHTML`, `key` and `ref`, or the listed ones, first.
    reserved_first: Option<ReservedFirst>,
    /// Locale for the comparison of names, `"auto"` by default.
    locale: Option<String>,
}

const RESERVED_PROPS: [&str; 4] = ["children", "dangerouslySetInnerHTML", "key", "ref"];

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires props to be in alphabetical order, with options for groups that go first or last.
    ///
    /// ### Why is this bad?
    ///
    /// A sorted list is faster to search.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <Hello lastName="Smith" firstName="John" />;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <Hello firstName="John" lastName="Smith" />;
    /// ```
    JsxSortProps,
    react,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce alphabetical order of JSX props.",
);

/// What the comparisons read from one prop.
struct Prop {
    /// Index among all attributes of the tag.
    index: usize,
    span: Span,
    name_span: Span,
    name: String,
    has_value: bool,
    is_multiline: bool,
}

/// `propName` of `jsx-ast-utils`.
fn prop_name(attribute: &JSXAttribute) -> String {
    match &attribute.name {
        JSXAttributeName::Identifier(identifier) => identifier.name.to_string(),
        JSXAttributeName::NamespacedName(name) => {
            format!("{}:{}", name.namespace.name, name.name.name)
        }
    }
}

/// `isCallbackPropName`: `/^on[A-Z]/`.
fn is_callback(name: &str) -> bool {
    name.strip_prefix("on")
        .is_some_and(|rest| rest.starts_with(|char: char| char.is_ascii_uppercase()))
}

/// Accented Latin letters by their base letter, in the order that Unicode collation gives them.
const ACCENTED: [(char, &str); 16] = [
    ('a', "áàăâǎåäãȧąā"),
    ('c', "ćĉčċç"),
    ('d', "ďđð"),
    ('e', "éèĕêěëėęē"),
    ('g', "ğĝǧġģ"),
    ('h', "ħ"),
    ('i', "íìĭîǐïĩįī"),
    ('l', "ĺľļł"),
    ('n', "ńǹňñņ"),
    ('o', "óòŏôǒöőõǫōø"),
    ('r', "ŕřŗ"),
    ('s', "śŝšş"),
    ('t', "ťţ"),
    ('u', "úùŭûǔůüűũųū"),
    ('y', "ýŷÿ"),
    ('z', "źžż"),
];

/// The weights of one collation element: letter, accent and case.
type Weight = (u32, u32, u32);

/// Latin letters that sort as a letter of their own, right behind another one.
const AFTER: [(char, char); 4] = [('ı', 'i'), ('ŋ', 'n'), ('ŧ', 't'), ('þ', 'z')];

/// Letters that sort like two, and behind those two only if nothing else differs.
const EXPANDED: [(char, char, char); 3] = [('ß', 's', 's'), ('æ', 'a', 'e'), ('œ', 'o', 'e')];

/// The weights of the next collation element of a name and how many bytes it takes.
///
/// This is the root collation of Unicode for the characters of names: `_`, `-`, `:` and `$`
/// before digits, digits before letters, and accents and case only as tie breaks. Other scripts
/// follow Latin by code point.
fn collation_element(text: &str, czech: bool) -> (Weight, usize) {
    let mut chars = text.chars();
    let Some(char) = chars.next() else { return ((0, 0, 0), 0) };
    let length = char.len_utf8();
    let is_upper = char.is_uppercase();
    let lower = char.to_lowercase().next().unwrap_or(char);
    // Czech and Slovak sort `ch` as one letter between `h` and `i`
    if czech && lower == 'c' && matches!(chars.next(), Some('h' | 'H')) {
        return (((u32::from('h') << 8) + 1, 0, u32::from(is_upper)), 2);
    }
    let (base, accent) = ACCENTED
        .iter()
        .find_map(|(base, accented)| {
            let rank = accented.chars().position(|accented| accented == lower)?;
            Some((*base, u32::try_from(rank).unwrap_or_default() + 1))
        })
        .unwrap_or((lower, 0));
    let primary = match base {
        '_' => 1,
        '-' => 2,
        ':' => 3,
        '.' => 4,
        '$' => 5,
        '0'..='9' => 16 + u32::from(base),
        'a'..='z' => u32::from(base) << 8,
        _ => AFTER.iter().find(|(letter, _)| *letter == base).map_or_else(
            || 0x0100_0000 + u32::from(base),
            |(_, before)| (u32::from(*before) << 8) + 2,
        ),
    };
    ((primary, accent, u32::from(is_upper)), length)
}

/// `a.localeCompare(b, locale)`, as far as names of props need it.
fn locale_compare(a: &str, b: &str, locale: &str) -> Ordering {
    let language = locale.split(['-', '_']).next().unwrap_or_default();
    let czech = language.eq_ignore_ascii_case("cs") || language.eq_ignore_ascii_case("sk");
    let weights = |text: &str| {
        let mut weights = vec![];
        let mut rest = text;
        while !rest.is_empty() {
            let mut chars = rest.chars();
            let char = chars.next().unwrap_or_default();
            if let Some((_, first, second)) =
                EXPANDED.iter().find(|(letter, ..)| char.to_lowercase().eq([*letter]))
            {
                let case = u32::from(char.is_uppercase());
                weights.extend([
                    (u32::from(*first) << 8, 1, case),
                    (u32::from(*second) << 8, 0, case),
                ]);
                rest = chars.as_str();
                continue;
            }
            let (weight, length) = collation_element(rest, czech);
            weights.push(weight);
            rest = &rest[length..];
        }
        weights
    };
    let (a, b) = (weights(a), weights(b));
    let level =
        |weights: &[Weight], pick: fn(&Weight) -> u32| weights.iter().map(pick).collect::<Vec<_>>();
    level(&a, |weight| weight.0)
        .cmp(&level(&b, |weight| weight.0))
        .then_with(|| level(&a, |weight| weight.1).cmp(&level(&b, |weight| weight.1)))
        .then_with(|| level(&a, |weight| weight.2).cmp(&level(&b, |weight| weight.2)))
}

/// The names of the listed values that are not reserved, as JavaScript writes them.
fn unreserved_words(names: &[Value]) -> Vec<String> {
    fn to_string(value: &Value) -> String {
        match value {
            Value::Null => String::new(),
            Value::String(text) => text.clone(),
            Value::Array(values) => values.iter().map(to_string).collect::<Vec<_>>().join(","),
            Value::Object(_) => "[object Object]".to_string(),
            value => value.to_string(),
        }
    }
    names
        .iter()
        .filter(|name| !name.as_str().is_some_and(|name| RESERVED_PROPS.contains(&name)))
        .map(to_string)
        .collect()
}

/// Which way round two groups go, or `Equal` if both or neither prop belongs to them.
fn first_if(a: bool, b: bool) -> Ordering {
    b.cmp(&a)
}

impl Config {
    fn locale(&self) -> &str {
        self.locale.as_deref().filter(|locale| !locale.is_empty()).unwrap_or("auto")
    }

    /// The reserved props to put first, if `reservedFirst` asks for any.
    fn reserved_list(&self) -> Option<Vec<&str>> {
        match self.reserved_first.as_ref()? {
            ReservedFirst::Enabled(false) => None,
            ReservedFirst::Enabled(true) => Some(RESERVED_PROPS.to_vec()),
            ReservedFirst::Names(names) => Some(names.iter().filter_map(Value::as_str).collect()),
        }
    }

    /// The message for a list of reserved props that the original refuses.
    fn reserved_error(&self) -> Option<String> {
        let ReservedFirst::Names(names) = self.reserved_first.as_ref()? else { return None };
        if names.is_empty() {
            return Some("A customized reserved first list must not be empty".to_string());
        }
        let words = unreserved_words(names);
        (!words.is_empty()).then(|| {
            format!(
                "A customized reserved first list must only contain a subset of React reserved props. Remove: {}",
                words.join(",")
            )
        })
    }

    /// `contextCompare`: the order that the fix puts two props in.
    fn compare(&self, a: &Prop, b: &Prop, reserved: Option<&[&str]>) -> Ordering {
        let mut order = Ordering::Equal;
        if let Some(reserved) = reserved {
            let is_reserved = |prop: &Prop| reserved.contains(&prop.name.as_str());
            order = order.then_with(|| first_if(is_reserved(a), is_reserved(b)));
        }
        if self.callbacks_last {
            order = order.then_with(|| is_callback(&a.name).cmp(&is_callback(&b.name)));
        }
        if self.shorthand_first {
            order = order.then_with(|| first_if(!a.has_value, !b.has_value));
        } else if self.shorthand_last {
            order = order.then_with(|| (!a.has_value).cmp(&!b.has_value));
        }
        match self.multiline {
            Multiline::First => {
                order = order.then_with(|| first_if(a.is_multiline, b.is_multiline));
            }
            Multiline::Last => order = order.then_with(|| a.is_multiline.cmp(&b.is_multiline)),
            Multiline::Ignore => {}
        }
        order.then_with(|| {
            let locale = self.locale();
            if self.no_sort_alphabetically {
                Ordering::Equal
            } else if self.ignore_case {
                locale_compare(&a.name.cow_to_lowercase(), &b.name.cow_to_lowercase(), locale)
            } else if a.name == b.name {
                Ordering::Equal
            } else if locale == "auto" {
                a.name.encode_utf16().cmp(b.name.encode_utf16())
            } else {
                locale_compare(&a.name, &b.name, locale)
            }
        })
    }

    /// The fix: sorts the props between two spreads, and moves a comment with its prop.
    /// Returns the span to replace and its new text.
    fn sorted(
        &self,
        attributes: &[JSXAttributeItem],
        reserved: Option<&[&str]>,
        source_code: &SourceCode,
    ) -> (Span, String) {
        let line = |offset| source_code.line_of(offset);
        // Each sortable prop with the end of what moves with it, and whether it goes last
        let mut groups: Vec<Vec<(Prop, u32, bool)>> = vec![];
        let mut index = 0;
        while index < attributes.len() {
            let item = &attributes[index];
            let previous = index.checked_sub(1).map(|index| &attributes[index]);
            let is_spread = matches!(item, JSXAttributeItem::SpreadAttribute(_));
            if previous.is_none_or(|previous| {
                matches!(previous, JSXAttributeItem::SpreadAttribute(_)) && !is_spread
            }) {
                groups.push(vec![]);
            }
            let JSXAttributeItem::Attribute(attribute) = item else {
                index += 1;
                continue;
            };
            let span = attribute.span;
            let next = attributes.get(index + 1);
            let comments = source_code.comments_after(span.end);
            let mut skip_next = false;
            let moved = match comments {
                [] => Some((span.end, false)),
                [comment] => {
                    let comment_line = line(comment.span.start);
                    if let Some(next) = next
                        && line(span.start) + 1 == comment_line
                    {
                        skip_next = true;
                        Some((next.span().end, true))
                    } else if line(span.start) != comment_line {
                        None
                    } else if comment.is_block() {
                        skip_next = next.is_some();
                        Some((next.map_or(comment.span.end, |next| next.span().end), true))
                    } else {
                        Some((comment.span.end, false))
                    }
                }
                [_, second, ..] => {
                    next.filter(|_| line(span.start) + 1 == line(second.span.start)).map(|next| {
                        skip_next = true;
                        let next_span = next.span();
                        let end = match source_code.comments_after(next_span.end) {
                            [comment] if line(next_span.start) == line(comment.span.start) => {
                                comment.span.end
                            }
                            _ => next_span.end,
                        };
                        (end, true)
                    })
                }
            };
            if let Some((end, to_end)) = moved
                && let Some(group) = groups.last_mut()
            {
                group.push((prop(attribute, index, source_code), end, to_end));
            }
            index += if skip_next { 2 } else { 1 };
        }

        // Each range and the text that goes there
        let mut moves: Vec<(Span, &str)> = vec![];
        for group in &groups {
            let mut sorted: Vec<&(Prop, u32, bool)> = group.iter().collect();
            sorted.sort_by(|a, b| a.2.cmp(&b.2).then_with(|| self.compare(&a.0, &b.0, reserved)));
            for ((old, old_end, _), (new, new_end, _)) in group.iter().zip(sorted) {
                moves.push((
                    Span::new(old.span.start, *old_end),
                    source_code.text_of(Span::new(new.span.start, *new_end)),
                ));
            }
        }
        // Nothing to move leaves the code as it is
        let (Some((first, _)), Some((last, _))) = (moves.first(), moves.last()) else {
            return (Span::empty(0), String::new());
        };
        let whole = Span::new(first.start, last.end);
        let mut text = String::new();
        let mut copied = whole.start;
        for (range, moved) in &moves {
            text.push_str(source_code.text_of(Span::new(copied, range.start.max(copied))));
            text.push_str(moved);
            copied = range.end;
        }
        (whole, text)
    }
}

/// Reads one prop. The check and the fix both call it.
fn prop(attribute: &JSXAttribute, index: usize, source_code: &SourceCode) -> Prop {
    let span = attribute.span;
    Prop {
        index,
        span,
        name_span: attribute.name.span(),
        name: prop_name(attribute),
        has_value: attribute.value.is_some(),
        is_multiline: !source_code.is_same_line(span.start, span.end),
    }
}

impl Rule for JsxSortProps {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        if element.attributes.len() < 2 && self.0.reserved_first.is_none() {
            return;
        }
        let config = &*self.0;
        let source_code = ctx.source_code();
        let mut reserved = config.reserved_list();
        let reserved_error = config.reserved_error();
        // `dangerouslySetInnerHTML` is only reserved on HTML elements
        if let Some(reserved) = &mut reserved
            && !element.name.to_string().starts_with(|char: char| char.is_ascii_lowercase())
        {
            reserved.retain(|name| *name != "dangerouslySetInnerHTML");
        }

        let locale = config.locale();
        let props: Vec<Option<Prop>> = element
            .attributes
            .iter()
            .enumerate()
            .map(|(index, item)| match item {
                JSXAttributeItem::Attribute(attribute) => {
                    Some(prop(attribute, index, &source_code))
                }
                JSXAttributeItem::SpreadAttribute(_) => None,
            })
            .collect();
        // Each prop is reported once for each message
        let mut reported: Vec<(usize, &str)> = vec![];
        let mut report = |prop: &Prop, message: &'static str| {
            if reported.contains(&(prop.index, message)) {
                return;
            }
            reported.push((prop.index, message));
            let (span, text) =
                config.sorted(&element.attributes, reserved.as_deref(), &source_code);
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn(message).with_label(prop.name_span),
                |fixer| fixer.replace(span, text),
            );
        };

        // The prop that the next one is compared with
        let mut memo = 0;
        for (index, decl) in props.iter().enumerate() {
            let Some(decl) = decl else {
                memo = index + 1;
                continue;
            };
            let Some(Some(previous)) = props.get(memo) else { continue };
            let lower = |name: &str| {
                if config.ignore_case {
                    name.cow_to_lowercase().into_owned()
                } else {
                    name.to_string()
                }
            };
            let (previous_name, name) = (lower(&previous.name), lower(&decl.name));
            let (was_callback, is_callback) =
                (is_callback(&previous.name), is_callback(&decl.name));

            if let Some(reserved) = &reserved {
                if let Some(message) = &reserved_error {
                    ctx.diagnostic(OxcDiagnostic::warn(message.clone()).with_label(decl.span));
                    continue;
                }
                let was_reserved = reserved.contains(&previous_name.as_str());
                let is_reserved = reserved.contains(&name.as_str());
                if was_reserved && !is_reserved {
                    memo = index;
                    continue;
                }
                if !was_reserved && is_reserved {
                    report(decl, "Reserved props must be listed before all other props");
                    continue;
                }
            }
            if config.callbacks_last {
                if !was_callback && is_callback {
                    memo = index;
                    continue;
                }
                if was_callback && !is_callback {
                    report(previous, "Callbacks must be listed after all other props");
                    continue;
                }
            }
            if config.shorthand_first {
                if decl.has_value && !previous.has_value {
                    memo = index;
                    continue;
                }
                if !decl.has_value && previous.has_value {
                    report(decl, "Shorthand props must be listed before all other props");
                    continue;
                }
            }
            if config.shorthand_last {
                if !decl.has_value && previous.has_value {
                    memo = index;
                    continue;
                }
                if decl.has_value && !previous.has_value {
                    report(previous, "Shorthand props must be listed after all other props");
                    continue;
                }
            }
            match config.multiline {
                Multiline::First => {
                    if previous.is_multiline && !decl.is_multiline {
                        memo = index;
                        continue;
                    }
                    if !previous.is_multiline && decl.is_multiline {
                        report(decl, "Multiline props must be listed before all other props");
                        continue;
                    }
                }
                Multiline::Last => {
                    if !previous.is_multiline && decl.is_multiline {
                        memo = index;
                        continue;
                    }
                    if previous.is_multiline && !decl.is_multiline {
                        report(previous, "Multiline props must be listed after all other props");
                        continue;
                    }
                }
                Multiline::Ignore => {}
            }
            let out_of_order = !config.no_sort_alphabetically
                && if config.ignore_case || locale != "auto" {
                    locale_compare(&previous_name, &name, locale) == Ordering::Greater
                } else {
                    is_after_in_utf16(&previous_name, &name)
                };
            if out_of_order {
                report(decl, "Props should be sorted alphabetically");
                continue;
            }
            memo = index;
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxSortProps>();
}
