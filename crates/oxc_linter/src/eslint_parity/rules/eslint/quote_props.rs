use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{ObjectExpression, ObjectMethodKind, ObjectPropertyKind, PropertyKey},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};
use oxc_syntax::{
    identifier::{is_identifier_part, is_identifier_start},
    number::ToJsString,
};

use crate::{
    AstNode,
    context::LintContext,
    rule::{Rule, TupleRuleConfig},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct QuoteProps(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Config(Mode, Option<Options>);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum Mode {
    /// Require quotes around every name.
    #[default]
    Always,
    /// Require quotes only where the name needs them.
    AsNeeded,
    /// Require one style within an object.
    Consistent,
    /// Require quotes around every name of an object if one of them needs quotes, else none.
    ConsistentAsNeeded,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
struct Options {
    /// Require quotes around reserved words.
    keywords: bool,
    /// Report quotes that are not needed. On unless set to `false`.
    unnecessary: Option<bool>,
    /// Require quotes around numbers.
    numbers: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires or disallows quotes around the names of object properties.
    ///
    /// ### Why is this bad?
    ///
    /// Mixing quoted and unquoted names makes an object harder to read.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const object = { foo: 1 };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const object = { "foo": 1 };
    /// ```
    QuoteProps,
    eslint,
    style,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Require quotes around object literal property names.",
);

/// The ES3 reserved words, which `keywords` refers to.
const KEYWORDS: [&str; 57] = [
    "abstract",
    "boolean",
    "break",
    "byte",
    "case",
    "catch",
    "char",
    "class",
    "const",
    "continue",
    "debugger",
    "default",
    "delete",
    "do",
    "double",
    "else",
    "enum",
    "export",
    "extends",
    "false",
    "final",
    "finally",
    "float",
    "for",
    "function",
    "goto",
    "if",
    "implements",
    "import",
    "in",
    "instanceof",
    "int",
    "interface",
    "long",
    "native",
    "new",
    "null",
    "package",
    "private",
    "protected",
    "public",
    "return",
    "short",
    "static",
    "super",
    "switch",
    "synchronized",
    "this",
    "throw",
    "throws",
    "transient",
    "true",
    "try",
    "typeof",
    "var",
    "void",
    "volatile",
];

fn is_keyword(word: &str) -> bool {
    KEYWORDS.contains(&word) || matches!(word, "while" | "with")
}

/// A property that ESTree calls `Property`.
struct Property<'n, 'a> {
    span: Span,
    key: &'n PropertyKey<'a>,
    /// Methods and shorthand properties are never checked.
    is_checked: bool,
}

impl Rule for QuoteProps {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if !matches!(
            node.kind(),
            AstKind::ObjectExpression(_)
                | AstKind::ObjectProperty(_)
                | AstKind::ObjectMethodProperty(_)
                | AstKind::BindingProperty(_)
                | AstKind::AssignmentTargetPropertyProperty(_)
        ) {
            return;
        }
        let Config(mode, _) = &*self.0;
        if let AstKind::ObjectExpression(object) = node.kind() {
            match mode {
                Mode::Consistent => self.check_consistency(object, false, ctx),
                Mode::ConsistentAsNeeded => self.check_consistency(object, true, ctx),
                Mode::Always | Mode::AsNeeded => {}
            }
            return;
        }
        if !matches!(mode, Mode::Always | Mode::AsNeeded) {
            return;
        }
        let property = match node.kind() {
            AstKind::ObjectProperty(property) => Property {
                span: property.span,
                key: &property.key,
                is_checked: !property.shorthand,
            },
            AstKind::ObjectMethodProperty(property) => Property {
                span: property.span,
                key: &property.key,
                is_checked: property.kind != ObjectMethodKind::Method,
            },
            // Patterns hold `Property` nodes too
            AstKind::BindingProperty(property) => Property {
                span: property.span,
                key: &property.key,
                is_checked: !property.shorthand,
            },
            AstKind::AssignmentTargetPropertyProperty(property) => {
                Property { span: property.span, key: &property.name, is_checked: true }
            }
            _ => return,
        };
        if !property.is_checked {
            return;
        }
        if *mode == Mode::Always {
            check_omitted_quotes(&property, ctx);
        } else {
            self.check_unnecessary_quotes(&property, ctx);
        }
    }
}

impl QuoteProps {
    fn options(&self) -> (bool, bool, bool) {
        let options = self.0.1.as_ref();
        (
            options.is_some_and(|options| options.keywords),
            options.is_none_or(|options| options.unnecessary != Some(false)),
            options.is_some_and(|options| options.numbers),
        )
    }

    fn check_unnecessary_quotes(&self, property: &Property, ctx: &LintContext) {
        let (keywords, unnecessary, numbers) = self.options();
        match property.key {
            PropertyKey::StaticStringLiteral(literal) => {
                // A lone surrogate is part of no name
                let Some(value) = literal.value.as_str() else { return };
                let Some(token) = single_token(value) else { return };
                if keywords && is_keyword(&token.value) {
                    return;
                }
                if unnecessary && are_quotes_redundant(&token, numbers) {
                    report_with_key(
                        property,
                        format!("Unnecessarily quoted property '{value}' found."),
                        value.to_string(),
                        ctx,
                    );
                }
            }
            PropertyKey::StaticIdentifier(name) if keywords && is_keyword(&name.name) => {
                report_with_key(
                    property,
                    format!("Unquoted reserved word '{}' used as key.", name.name),
                    format!("\"{}\"", name.name),
                    ctx,
                );
            }
            PropertyKey::StaticNumericLiteral(_) | PropertyKey::StaticBigIntLiteral(_)
                if numbers =>
            {
                let Some(value) = number_value(property.key) else { return };
                report_with_key(
                    property,
                    format!("Unquoted number literal '{value}' used as key."),
                    format!("\"{value}\""),
                    ctx,
                );
            }
            _ => {}
        }
    }

    fn check_consistency(
        &self,
        object: &ObjectExpression,
        check_redundancy: bool,
        ctx: &LintContext,
    ) {
        let (keywords, _, _) = self.options();
        let mut quoted = Vec::new();
        let mut unquoted = Vec::new();
        let mut keyword_name = None;
        let mut necessary_quotes = false;

        for property in &object.properties {
            let property = match property {
                ObjectPropertyKind::ObjectProperty(property) if !property.shorthand => {
                    Property { span: property.span, key: &property.key, is_checked: true }
                }
                ObjectPropertyKind::MethodProperty(property)
                    if property.kind != ObjectMethodKind::Method =>
                {
                    Property { span: property.span, key: &property.key, is_checked: true }
                }
                _ => continue,
            };
            match property.key {
                PropertyKey::StaticStringLiteral(literal) => {
                    if check_redundancy {
                        let token = literal.value.as_str().and_then(single_token);
                        necessary_quotes = necessary_quotes
                            || token.is_none_or(|token| {
                                !are_quotes_redundant(&token, false)
                                    || (keywords && is_keyword(&token.value))
                            });
                    }
                    quoted.push(property);
                }
                PropertyKey::StaticIdentifier(name)
                    if keywords && check_redundancy && is_keyword(&name.name) =>
                {
                    necessary_quotes = true;
                    keyword_name = Some(name.name.as_str());
                    unquoted.push(property);
                }
                PropertyKey::StaticIdentifier(_)
                | PropertyKey::StaticNumericLiteral(_)
                | PropertyKey::StaticBigIntLiteral(_) => unquoted.push(property),
                // Computed names
                _ => {}
            }
        }

        if check_redundancy && !quoted.is_empty() && !necessary_quotes {
            for property in &quoted {
                if let PropertyKey::StaticStringLiteral(literal) = property.key
                    && let Some(value) = literal.value.as_str()
                {
                    report_with_key(
                        property,
                        "Properties shouldn't be quoted as all quotes are redundant.".to_string(),
                        value.to_string(),
                        ctx,
                    );
                }
            }
        } else if let Some(keyword) = keyword_name
            && !unquoted.is_empty()
        {
            for property in &unquoted {
                let Some(quoted_key) = quoted_key(property.key) else { continue };
                report_with_key(
                    property,
                    format!("Properties should be quoted as '{keyword}' is a reserved word."),
                    quoted_key,
                    ctx,
                );
            }
        } else if !quoted.is_empty() {
            for property in &unquoted {
                let (Some(name), Some(quoted_key)) =
                    (unquoted_name(property.key), quoted_key(property.key))
                else {
                    continue;
                };
                report_with_key(
                    property,
                    format!("Inconsistently quoted property '{name}' found."),
                    quoted_key,
                    ctx,
                );
            }
        }
    }
}

fn check_omitted_quotes(property: &Property, ctx: &LintContext) {
    let (Some(name), Some(quoted_key)) = (unquoted_name(property.key), quoted_key(property.key))
    else {
        return;
    };
    report_with_key(property, format!("Unquoted property '{name}' found."), quoted_key, ctx);
}

/// Reports the property and replaces its key.
fn report_with_key(property: &Property, message: String, key: String, ctx: &LintContext) {
    let span = property.key.span();
    ctx.diagnostic_with_fix(OxcDiagnostic::warn(message).with_label(property.span), |fixer| {
        fixer.replace(span, key)
    });
}

/// The value of a number or bigint key, as JavaScript prints it.
fn number_value(key: &PropertyKey) -> Option<String> {
    match key {
        PropertyKey::StaticNumericLiteral(literal) => Some(literal.value.to_js_string()),
        PropertyKey::StaticBigIntLiteral(literal) => Some(literal.value.to_string()),
        _ => None,
    }
}

/// Name of a key that has no quotes and is not computed.
fn unquoted_name(key: &PropertyKey) -> Option<String> {
    match key {
        PropertyKey::StaticIdentifier(name) => Some(name.name.to_string()),
        PropertyKey::PrivateIdentifier(name) => Some(name.name.to_string()),
        _ => number_value(key),
    }
}

fn quoted_key(key: &PropertyKey) -> Option<String> {
    // The original writes the `value` of the key, which `#a` in an object literal does not have
    if matches!(key, PropertyKey::PrivateIdentifier(_)) {
        return Some("\"undefined\"".to_string());
    }
    unquoted_name(key).map(|name| format!("\"{name}\""))
}

/// The only token of a string, as espree would read it in ES5.
struct SingleToken {
    value: String,
    is_number: bool,
}

/// Whether `text` is one name or number. Any other token never makes quotes redundant.
///
/// Stands in for `espree.tokenize`, which the original runs with its default `ecmaVersion` of 5.
fn single_token(text: &str) -> Option<SingleToken> {
    let first = text.chars().next()?;
    if first.is_ascii_digit() {
        // Only the form that JavaScript itself prints counts, so no other needs to be read
        let is_canonical = text.parse::<f64>().is_ok_and(|number| number.to_js_string() == text);
        return is_canonical.then(|| SingleToken { value: text.to_string(), is_number: true });
    }
    let mut value = String::new();
    let mut chars = text.chars();
    let mut has_escape = false;
    while let Some(mut char) = chars.next() {
        if char == '\\' {
            has_escape = true;
            if chars.next() != Some('u') {
                return None;
            }
            let digits: String = chars.by_ref().take(4).collect();
            if digits.len() != 4 || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return None;
            }
            char = char::from_u32(u32::from_str_radix(&digits, 16).ok()?)?;
        }
        // ES5 names hold no characters above U+FFFF
        let is_allowed = char <= '\u{ffff}'
            && if value.is_empty() { is_identifier_start(char) } else { is_identifier_part(char) };
        if !is_allowed {
            return None;
        }
        value.push(char);
    }
    // A reserved word may not be written with an escape
    if has_escape && is_keyword(&value) {
        return None;
    }
    Some(SingleToken { value, is_number: false })
}

fn are_quotes_redundant(token: &SingleToken, skip_numbers: bool) -> bool {
    !(token.is_number && skip_numbers)
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<QuoteProps>();
}
