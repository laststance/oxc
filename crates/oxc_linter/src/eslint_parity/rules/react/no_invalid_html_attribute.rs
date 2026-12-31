use cow_utils::CowUtils;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        Argument, ArrayExpressionElement, CallExpression, Expression, JSXAttribute,
        JSXAttributeItem, JSXAttributeName, JSXAttributeValue, JSXElementName, JSXExpression,
        ObjectMethodKind, ObjectPropertyKind, PropertyKey,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};
use oxc_syntax::number::ToJsString;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{
        SourceCode,
        source_code::is_whitespace,
        utils::{
            ecma_regex::EcmaRegex,
            js_text::{js_text, jsx_attribute_text},
        },
    },
    fixer::{RuleFix, RuleFixer},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoInvalidHtmlAttribute(Box<Config>);

/// An attribute that the rule can check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Attribute {
    Rel,
}

/// The attributes to check, `rel` without the option.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
struct Config(Vec<Attribute>);

impl Default for Config {
    fn default() -> Self {
        Self(vec![Attribute::Rel])
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows values of the `rel` attribute that HTML does not have, or not on this element.
    ///
    /// ### Why is this bad?
    ///
    /// The browser ignores such a value, so the link does not do what it says.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <a rel="alternat"></a>
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <a rel="alternate"></a>
    /// ```
    NoInvalidHtmlAttribute,
    react,
    correctness,
    tokens,
    suggestion,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow invalid values of HTML attributes.",
);

/// The elements that may have `rel`.
const REL_ELEMENTS: [&str; 4] = ["link", "a", "area", "form"];

// The tables below are those of the original, copied by a script.
/// Each value of `rel` and the elements that may have it.
const REL_VALUES: &[(&str, &[&str])] = &[
    ("alternate", &["link", "area", "a"]),
    ("apple-touch-icon", &["link"]),
    ("apple-touch-startup-image", &["link"]),
    ("author", &["link", "area", "a"]),
    ("bookmark", &["area", "a"]),
    ("canonical", &["link"]),
    ("dns-prefetch", &["link"]),
    ("external", &["area", "a", "form"]),
    ("help", &["link", "area", "a", "form"]),
    ("icon", &["link"]),
    ("license", &["link", "area", "a", "form"]),
    ("manifest", &["link"]),
    ("mask-icon", &["link"]),
    ("modulepreload", &["link"]),
    ("next", &["link", "area", "a", "form"]),
    ("nofollow", &["area", "a", "form"]),
    ("noopener", &["area", "a", "form"]),
    ("noreferrer", &["area", "a", "form"]),
    ("opener", &["area", "a", "form"]),
    ("pingback", &["link"]),
    ("preconnect", &["link"]),
    ("prefetch", &["link"]),
    ("preload", &["link"]),
    ("prerender", &["link"]),
    ("prev", &["link", "area", "a", "form"]),
    ("search", &["link", "area", "a", "form"]),
    ("shortcut", &["link"]),
    ("shortcut icon", &["link"]),
    ("stylesheet", &["link"]),
    ("tag", &["area", "a"]),
];

/// Sorted. Other elements are not checked.
const HTML_ELEMENTS: &[&str] = &[
    "a",
    "abbr",
    "acronym",
    "address",
    "applet",
    "area",
    "article",
    "aside",
    "audio",
    "b",
    "base",
    "basefont",
    "bdi",
    "bdo",
    "bgsound",
    "big",
    "blink",
    "blockquote",
    "body",
    "br",
    "button",
    "canvas",
    "caption",
    "center",
    "cite",
    "code",
    "col",
    "colgroup",
    "content",
    "data",
    "datalist",
    "dd",
    "del",
    "details",
    "dfn",
    "dialog",
    "dir",
    "div",
    "dl",
    "dt",
    "em",
    "embed",
    "fieldset",
    "figcaption",
    "figure",
    "font",
    "footer",
    "form",
    "frame",
    "frameset",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "head",
    "header",
    "hgroup",
    "hr",
    "html",
    "i",
    "iframe",
    "image",
    "img",
    "input",
    "ins",
    "kbd",
    "keygen",
    "label",
    "legend",
    "li",
    "link",
    "main",
    "map",
    "mark",
    "marquee",
    "math",
    "menu",
    "menuitem",
    "meta",
    "meter",
    "nav",
    "nobr",
    "noembed",
    "noframes",
    "noscript",
    "object",
    "ol",
    "optgroup",
    "option",
    "output",
    "p",
    "param",
    "picture",
    "plaintext",
    "portal",
    "pre",
    "progress",
    "q",
    "rb",
    "rp",
    "rt",
    "rtc",
    "ruby",
    "s",
    "samp",
    "script",
    "section",
    "select",
    "shadow",
    "slot",
    "small",
    "source",
    "spacer",
    "span",
    "strike",
    "strong",
    "style",
    "sub",
    "summary",
    "sup",
    "svg",
    "table",
    "tbody",
    "td",
    "template",
    "textarea",
    "tfoot",
    "th",
    "thead",
    "time",
    "title",
    "tr",
    "track",
    "tt",
    "u",
    "ul",
    "var",
    "video",
    "wbr",
    "xmp",
];

const ONLY_MEANINGFUL_FOR: &str =
    "The ”rel“ attribute only has meaning on the tags: \"<link>\", \"<a>\", \"<area>\", \"<form>\"";
const ONLY_STRINGS: &str = "“rel” attribute only supports strings.";
const NO_EMPTY: &str = "An empty “rel” attribute is meaningless.";
const SPACE_DELIMITED: &str = "”rel“ attribute values should be space delimited.";
const NO_METHOD: &str = "The ”rel“ attribute cannot be a method.";

fn report(message: String, span: Span, ctx: &LintContext) {
    ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
}

/// Reports with the one suggestion that the original has for the problem.
fn suggest(
    message: String,
    span: Span,
    suggestion: &str,
    fix: impl FnOnce(RuleFixer) -> RuleFix,
    ctx: &LintContext,
) {
    let fix = fix(RuleFixer::new(FixKind::Suggestion, ctx)).with_message(suggestion.to_string());
    ctx.diagnostic_with_suggestions(OxcDiagnostic::warn(message).with_label(span), [fix]);
}

/// The elements on which a value of `rel` is allowed.
fn elements_of(value: &str) -> Option<&'static [&'static str]> {
    REL_VALUES.iter().find(|(known, _)| *known == value).map(|(_, tags)| *tags)
}

fn never_valid(value: &str) -> String {
    format!("“{value}” is never a valid “rel” attribute value.")
}

fn not_valid_for(value: &str, element: &str) -> String {
    format!("“{value}” is not a valid “rel” attribute value for <{element}>.")
}

fn is_blank_unit(unit: u16) -> bool {
    char::from_u32(u32::from(unit)).is_some_and(is_whitespace)
}

/// The runs of units that are all blank, or all not, as `/(\s+)/g` and `/(\S+)/g` find them.
fn runs(units: &[u16], blank: bool) -> Vec<(usize, usize)> {
    let mut runs = vec![];
    let mut at = 0;
    while at < units.len() {
        let start = at;
        while at < units.len() && is_blank_unit(units[at]) == blank {
            at += 1;
        }
        if at > start {
            runs.push((start, at));
        } else {
            at += 1;
        }
    }
    runs
}

/// What `/(?=(\b\S+\s*\S+))/g` captures: at the start of each word, that word and the next.
fn pairs(units: &[u16]) -> Vec<&[u16]> {
    let is_word = |unit: &u16| {
        u8::try_from(*unit).is_ok_and(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    };
    let end_of = |from: usize, blank: bool| {
        from + units[from..].iter().take_while(|unit| is_blank_unit(**unit) == blank).count()
    };
    (0..units.len())
        .filter_map(|at| {
            let before = at.checked_sub(1).is_some_and(|before| is_word(&units[before]));
            if before == is_word(&units[at]) || is_blank_unit(units[at]) {
                return None;
            }
            let first = end_of(at, false);
            let next = end_of(first, true);
            if next < units.len() {
                Some(&units[at..end_of(next, false)])
            } else {
                // Without a next word, the two `\S+` share this one
                (first - at >= 2).then(|| &units[at..first])
            }
        })
        .collect()
}

/// `checkLiteralValueNode` for a string: its values one by one, their order and the spaces.
///
/// @param `literal` - Where the string is written.
/// @param `owner` - What holds the string: the attribute, or its `{}`.
fn check_text(
    text: &str,
    literal: Span,
    owner: Span,
    element: &str,
    source_code: &SourceCode,
    ctx: &LintContext,
) {
    if text.chars().all(is_whitespace) {
        let suggestion = "\"remove empty attribute rel\"";
        suggest(NO_EMPTY.to_string(), literal, suggestion, |fixer| fixer.delete_range(owner), ctx);
        return;
    }
    let units: Vec<u16> = text.encode_utf16().collect();
    // The original counts in the decoded string from behind the quote, also where entities or
    // escapes make the source longer
    let start = literal.start + 1;
    let range = |(from, to): (usize, usize)| {
        Span::new(source_code.offset_after(start, from), source_code.offset_after(start, to))
    };
    for run in runs(&units, false) {
        let value = String::from_utf16_lossy(&units[run.0..run.1]);
        let message = match elements_of(&value) {
            None => never_valid(&value),
            Some(elements) if !elements.contains(&element) => not_valid_for(&value, element),
            Some(_) => continue,
        };
        let suggestion = format!("“remove invalid attribute {value}”");
        suggest(message, literal, &suggestion, |fixer| fixer.delete_range(range(run)), ctx);
    }
    for pair in pairs(&units) {
        let words: Vec<&[u16]> = pair.split(|unit| *unit == u16::from(b' ')).collect();
        let is = |word: &[u16], text: &str| word.iter().copied().eq(text.encode_utf16());
        // `shortcut` has to be followed by `icon`
        if !words.first().is_some_and(|word| is(word, "shortcut"))
            || words.last().is_some_and(|word| is(word, "icon"))
        {
            continue;
        }
        let message = match words.get(1).filter(|word| !word.is_empty()) {
            Some(second) => format!(
                "“shortcut” can not be directly followed by “{}” without “icon”.",
                String::from_utf16_lossy(second)
            ),
            None => "“shortcut” must be directly followed by “icon”.".to_string(),
        };
        report(message, literal, ctx);
    }
    let end = source_code.utf16_offset(literal.end);
    for run in runs(&units, true) {
        let suggestion = "remove whitespaces in “rel”";
        let is_at_edge = run.0 == 0 || source_code.utf16_offset(start) + run.1 + 1 == end;
        if is_at_edge {
            let fix = |fixer: RuleFixer| fixer.delete_range(range(run));
            suggest(SPACE_DELIMITED.to_string(), literal, suggestion, fix, ctx);
        } else if units[run.0..run.1] != [u16::from(b' ')] {
            let fix = |fixer: RuleFixer| fixer.replace(range(run), " ");
            suggest(SPACE_DELIMITED.to_string(), literal, suggestion, fix, ctx);
        }
    }
}

/// `checkAttribute`, for a `rel` of an HTML element.
fn check_attribute(attribute: &JSXAttribute, name_span: Span, element: &str, ctx: &LintContext) {
    let remove = |fixer: RuleFixer| fixer.delete_range(attribute.span);
    if !REL_ELEMENTS.contains(&element) {
        let suggestion = "\"remove rel\"";
        suggest(ONLY_MEANINGFUL_FOR.to_string(), name_span, suggestion, remove, ctx);
        return;
    }
    let Some(value) = &attribute.value else {
        let suggestion = "\"remove empty attribute rel\"";
        suggest(NO_EMPTY.to_string(), name_span, suggestion, remove, ctx);
        return;
    };
    // A literal that is not a string
    let only_strings = |literal: Span| {
        let suggestion = "remove non-string value in “rel”";
        suggest(ONLY_STRINGS.to_string(), literal, suggestion, remove, ctx);
    };
    match value {
        JSXAttributeValue::StringLiteral(literal) => {
            let text = jsx_attribute_text(literal, ctx);
            let source_code = ctx.source_code();
            check_text(&text, literal.span, attribute.span, element, &source_code, ctx);
        }
        JSXAttributeValue::ExpressionContainer(container) => {
            let JSXExpression::EmptyExpression(_) = &container.expression else {
                let Some(expression) = container.expression.as_expression() else { return };
                match expression.without_parentheses() {
                    Expression::StringLiteral(literal) => {
                        let text = js_text(literal.value);
                        let source_code = ctx.source_code();
                        check_text(&text, literal.span, container.span, element, &source_code, ctx);
                    }
                    literal @ (Expression::NumericLiteral(_)
                    | Expression::BooleanLiteral(_)
                    | Expression::NullLiteral(_)
                    | Expression::BigIntLiteral(_)
                    | Expression::RegExpLiteral(_)) => only_strings(literal.span()),
                    Expression::ObjectExpression(_) => {
                        let suggestion = "\"remove rel\"";
                        suggest(ONLY_STRINGS.to_string(), container.span, suggestion, remove, ctx);
                    }
                    Expression::Identifier(identifier) if identifier.name == "undefined" => {
                        let suggestion = "\"remove rel\"";
                        suggest(ONLY_STRINGS.to_string(), container.span, suggestion, remove, ctx);
                    }
                    _ => {}
                }
                return;
            };
        }
        // The original crashes on an element as the value
        _ => {}
    }
}

/// What `value.value` of a literal in `createElement` is, as far as the rule reads it.
struct Literal {
    /// `String(value)`.
    text: String,
    is_string: bool,
    /// Flags and pattern, for a regular expression.
    regex: Option<(String, String)>,
}

fn literal_of(expression: &Expression) -> Option<Literal> {
    let plain = |text: String| Some(Literal { text, is_string: false, regex: None });
    match expression {
        Expression::StringLiteral(literal) => Some(Literal {
            text: js_text(literal.value).into_owned(),
            is_string: true,
            regex: None,
        }),
        Expression::NumericLiteral(literal) => plain(literal.value.to_js_string()),
        Expression::BooleanLiteral(literal) => plain(literal.value.to_string()),
        Expression::NullLiteral(_) => plain("null".to_string()),
        Expression::BigIntLiteral(literal) => plain(literal.value.to_string()),
        Expression::RegExpLiteral(literal) => {
            let pattern = literal.regex.pattern.text.to_string();
            let flags = literal.regex.flags.to_string();
            Some(Literal {
                text: format!("/{pattern}/{flags}"),
                is_string: false,
                regex: Some((pattern, flags)),
            })
        }
        _ => None,
    }
}

/// `raw.replace(value, "")`, which reads a regular expression as a pattern.
fn without_value(raw: &str, literal: &Literal) -> String {
    let Some((pattern, flags)) = &literal.regex else {
        return raw.cow_replacen(&literal.text, "", 1).into_owned();
    };
    let found = EcmaRegex::new(pattern, flags).ok().and_then(|regex| regex.find(raw));
    match found {
        Some(found) => format!("{}{}", &raw[..found.start], &raw[found.end..]),
        None => raw.to_string(),
    }
}

/// `checkPropValidValue`.
fn check_prop_value(value: &Expression, element: &str, ctx: &LintContext) {
    let value = value.without_parentheses();
    let Some(literal) = literal_of(value) else { return };
    let span = value.span();
    let raw = ctx.source_range(span);
    let elements = literal.is_string.then(|| elements_of(&literal.text)).flatten();
    let Some(elements) = elements else {
        let suggestion = format!("“remove invalid attribute {}”", literal.text);
        let text = without_value(raw, &literal);
        let fix = |fixer: RuleFixer| fixer.replace(span, text);
        suggest(never_valid(&literal.text), span, &suggestion, fix, ctx);
        return;
    };
    if !elements.contains(&element) {
        report(not_valid_for(raw, element), span, ctx);
    }
}

/// `checkCreateProps`, for the props of a `React.createElement` call with a literal as the element.
///
/// @param `element` - The element, or `None` for a literal that is not a string.
fn check_props(call: &CallExpression, element: Option<&str>, ctx: &LintContext) {
    let Some(Expression::ObjectExpression(props)) = call
        .arguments
        .get(1)
        .and_then(Argument::as_expression)
        .map(Expression::without_parentheses)
    else {
        return;
    };
    for property in &props.properties {
        let (key, span) = match property {
            ObjectPropertyKind::ObjectProperty(property) => (&property.key, property.span),
            ObjectPropertyKind::MethodProperty(method) => (&method.key, method.span),
            ObjectPropertyKind::SpreadProperty(_) => continue,
        };
        // A computed `[rel]` has an `Identifier` as its key too
        let (name, is_computed) = match key {
            PropertyKey::StaticIdentifier(name) => (name.name.as_str(), false),
            key => match key.as_expression().map(Expression::without_parentheses) {
                Some(Expression::Identifier(name)) => (name.name.as_str(), true),
                _ => continue,
            },
        };
        if name != "rel" {
            continue;
        }
        let Some(element) = element.filter(|element| REL_ELEMENTS.contains(element)) else {
            report(ONLY_MEANINGFUL_FOR.to_string(), key.span(), ctx);
            continue;
        };
        let ObjectPropertyKind::ObjectProperty(property) = property else {
            // Getters and setters are no methods, and their function is no literal
            if let ObjectPropertyKind::MethodProperty(method) = property
                && method.kind == ObjectMethodKind::Method
            {
                report(NO_METHOD.to_string(), span, ctx);
            }
            continue;
        };
        if property.shorthand || is_computed {
            continue;
        }
        match property.value.without_parentheses() {
            Expression::ArrayExpression(array) => {
                // The original crashes on a hole
                for value in array.elements.iter().filter_map(ArrayExpressionElement::as_expression)
                {
                    check_prop_value(value, element, ctx);
                }
            }
            value => check_prop_value(value, element, ctx),
        }
    }
}

/// `isValidCreateElement`: a call of `React.createElement`, whatever the pragma is.
fn is_react_create_element(call: &CallExpression) -> bool {
    let (object, name) = match call.callee.without_parentheses() {
        Expression::StaticMemberExpression(member) => {
            (&member.object, member.property.name.as_str())
        }
        Expression::ComputedMemberExpression(member) => {
            match member.expression.without_parentheses() {
                Expression::Identifier(property) => (&member.object, property.name.as_str()),
                _ => return false,
            }
        }
        Expression::PrivateFieldExpression(member) => (&member.object, member.field.name.as_str()),
        _ => return false,
    };
    name == "createElement"
        && matches!(
            object.without_parentheses(),
            Expression::Identifier(object) if object.name == "React"
        )
}

impl Rule for NoInvalidHtmlAttribute {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if self.0.0.is_empty() {
            return;
        }
        match node.kind() {
            AstKind::JSXOpeningElement(element) => {
                let name = match &element.name {
                    JSXElementName::Identifier(name) => name.name.as_str(),
                    JSXElementName::IdentifierReference(name) => name.name.as_str(),
                    _ => return,
                };
                if HTML_ELEMENTS.binary_search(&name).is_err() {
                    return;
                }
                for item in &element.attributes {
                    if let JSXAttributeItem::Attribute(attribute) = item
                        && let JSXAttributeName::Identifier(identifier) = &attribute.name
                        && identifier.name == "rel"
                    {
                        check_attribute(attribute, identifier.span, name, ctx);
                    }
                }
            }
            AstKind::CallExpression(call) if is_react_create_element(call) => {
                let Some(first) = call.arguments.first().and_then(Argument::as_expression) else {
                    return;
                };
                let Some(literal) = literal_of(first.without_parentheses()) else { return };
                let element = literal.is_string.then_some(literal.text.as_str());
                // Elements that are no HTML are not checked
                if element.is_some_and(|element| HTML_ELEMENTS.binary_search(&element).is_err()) {
                    return;
                }
                check_props(call, element, ctx);
            }
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoInvalidHtmlAttribute>();
}
