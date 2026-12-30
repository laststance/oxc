use std::borrow::Cow;

use schemars::JsonSchema;
use serde::Deserialize;

use cow_utils::CowUtils;
use oxc_ast::{
    AstKind,
    ast::{Argument, Expression, RegExpLiteral, TaggedTemplateExpression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        eslint_a::{is_global_reference, skip_chain_to_member, static_member_name},
        eslint_blocks::can_tokens_be_adjacent,
        js_text::{js_text, units},
        reference_tracker::{TraceMap, global_references},
        regexpp::{LATEST_ECMA_VERSION, Mode, parse_pattern},
        scope_manager::ecma_version,
    },
    fixer::{RuleFix, RuleFixer},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct PreferRegexLiterals(Config);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Also report `RegExp()` around a regular expression literal.
    disallow_redundant_wrapping: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a regular expression literal instead of `RegExp()` with constant strings.
    ///
    /// ### Why is this bad?
    ///
    /// The literal needs no double backslashes, and a mistake in it fails when the file loads.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const digits = new RegExp("\\d+");
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const digits = /\d+/;
    /// ```
    PreferRegexLiterals,
    eslint,
    style,
    tokens,
    suggestion,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow use of the `RegExp` constructor in favor of literals.",
);

/// Tokens that a regular expression literal can follow.
const PRECEDING_TOKENS: [&str; 62] = [
    "(",
    ";",
    "[",
    ",",
    "=",
    "+",
    "*",
    "-",
    "?",
    "~",
    "%",
    "**",
    "!",
    "typeof",
    "instanceof",
    "&&",
    "||",
    "??",
    "return",
    "...",
    "delete",
    "void",
    "in",
    "<",
    ">",
    "<=",
    ">=",
    "==",
    "===",
    "!=",
    "!==",
    "<<",
    ">>",
    ">>>",
    "&",
    "|",
    "^",
    ":",
    "{",
    "=>",
    "*=",
    "<<=",
    ">>=",
    ">>>=",
    "^=",
    "|=",
    "&=",
    "??=",
    "||=",
    "&&=",
    "**=",
    "+=",
    "-=",
    "/=",
    "%=",
    "/",
    "do",
    "break",
    "continue",
    "debugger",
    "case",
    "throw",
];

const CALL_OR_CONSTRUCT: [(&str, TraceMap); 1] = [("RegExp", TraceMap::CALL_OR_CONSTRUCT)];

/// The value of a string, a template without `${}`, or `String.raw` on one.
fn static_text<'a>(expression: &Expression<'a>, ctx: &LintContext<'a>) -> Option<Cow<'a, str>> {
    match expression.without_parentheses() {
        Expression::StringLiteral(literal) => Some(js_text(literal.value)),
        Expression::TemplateLiteral(template) if template.expressions.is_empty() => {
            template.quasis.first()?.value.cooked.map(js_text)
        }
        Expression::TaggedTemplateExpression(tagged) => raw_text(tagged, ctx),
        _ => None,
    }
}

fn raw_text<'a>(
    tagged: &TaggedTemplateExpression<'a>,
    ctx: &LintContext<'a>,
) -> Option<Cow<'a, str>> {
    let member = skip_chain_to_member(&tagged.tag)?;
    let Expression::Identifier(object) = member.object().without_parentheses() else {
        return None;
    };
    if object.name != "String"
        || static_member_name(member).is_none_or(|name| name != "raw")
        || !is_global_reference(ctx.scope_manager(), "String", object.node_id())
        || !tagged.quasi.expressions.is_empty()
    {
        return None;
    }
    let raw = tagged.quasi.quasis.first()?.value.raw.as_str();
    // A line break in a template counts as `\n`
    Some(if raw.contains('\r') {
        Cow::Owned(raw.cow_replace("\r\n", "\n").cow_replace('\r', "\n").into_owned())
    } else {
        Cow::Borrowed(raw)
    })
}

/// The regular expression literal that an argument is.
fn literal_of<'c, 'a>(argument: &'c Argument<'a>) -> Option<&'c RegExpLiteral<'a>> {
    match argument.as_expression()?.without_parentheses() {
        Expression::RegExpLiteral(literal) => Some(literal),
        _ => None,
    }
}

/// Puts a backslash form in place of the line breaks, tabs and `/` of a valid pattern.
fn escaped(pattern: &str) -> String {
    let escape = |char| match char {
        '\n' => Some("\\n"),
        '\r' => Some("\\r"),
        '\t' => Some("\\t"),
        '\u{b}' => Some("\\v"),
        '\u{c}' => Some("\\f"),
        _ => None,
    };
    let mut result = String::with_capacity(pattern.len());
    let mut chars = pattern.chars();
    while let Some(char) = chars.next() {
        if char == '\\' {
            // The backslash goes away if a character follows that gets one anyway
            let next = chars.next();
            if let Some(text) = next.and_then(escape) {
                result.push_str(text);
            } else {
                result.push(char);
                result.extend(next);
            }
        } else if char == '/' {
            result.push_str("\\/");
        } else if let Some(text) = escape(char) {
            result.push_str(text);
        } else {
            result.push(char);
        }
    }
    result
}

/// Matches patterns that only have characters which a literal can hold.
fn is_printable(pattern: &str) -> bool {
    pattern.chars().all(|char| {
        char.is_ascii_alphanumeric()
            || "-_\\[](){} \t\r\n\u{b}\u{c}!@#$%^&*+=/~`.><?,'\"|:;".contains(char)
    })
}

/// Whether the flags are all known to this version, and none comes twice.
fn are_valid_flags(flags: &str, version: u64) -> bool {
    flags.char_indices().all(|(at, flag)| {
        let since = match flag {
            'g' | 'i' | 'm' => 0,
            'u' | 'y' => 2015,
            's' => 2018,
            'd' => 2022,
            'v' => 2024,
            _ => return false,
        };
        version >= since && !flags[..at].contains(flag)
    })
}

/// Checks one call of `RegExp`.
struct Call<'c, 'a> {
    span: Span,
    arguments: &'c [Argument<'a>],
    ctx: &'c LintContext<'a>,
    /// The ECMAScript version that `regexpp` gets.
    version: u64,
}

impl<'a> Call<'_, 'a> {
    /// The value of an argument that is a static string.
    fn text(&self, argument: &Argument<'a>) -> Option<Cow<'a, str>> {
        static_text(argument.as_expression()?, self.ctx)
    }

    /// Whether a literal with this pattern and these flags can take the place of the call.
    fn can_fix_to(&self, pattern: &str, flags: Option<&str>) -> bool {
        let ctx = self.ctx;
        let source_code = ctx.source_code();
        let mode = Mode::of(flags.unwrap_or_default());
        ctx.comments_range(self.span.start..self.span.end).next().is_none()
            && source_code
                .token_before(self.span.start)
                .is_none_or(|token| PRECEDING_TOKENS.contains(&source_code.value(token)))
            && parse_pattern(&units(pattern), mode, self.version).is_ok()
            && are_valid_flags(flags.unwrap_or_default(), self.version)
    }

    /// Replaces the call, with spaces where the literal would grow into a neighbor.
    fn replace(&self, literal: &str, message: String) -> RuleFix {
        let source_code = self.ctx.source_code();
        let span = self.span;
        let needs_before = source_code.token_before(span.start).is_some_and(|before| {
            before.end() == span.start
                && !can_tokens_be_adjacent(
                    before.kind(),
                    source_code.value(before),
                    Some(Kind::RegExp),
                    literal,
                )
        });
        let needs_after = source_code.token_after(span.end).is_some_and(|after| {
            after.start() == span.end
                && !can_tokens_be_adjacent(
                    Kind::RegExp,
                    literal,
                    Some(after.kind()),
                    source_code.value(after),
                )
        });
        let prefix = if needs_before { " " } else { "" };
        let suffix = if needs_after { " " } else { "" };
        RuleFixer::new(FixKind::Suggestion, self.ctx)
            .replace(span, format!("{prefix}{literal}{suffix}"))
            .with_message(message)
    }

    fn report(&self, message: &'static str, suggestions: Vec<RuleFix>) {
        let diagnostic = OxcDiagnostic::warn(message).with_label(self.span);
        if suggestions.is_empty() {
            self.ctx.diagnostic(diagnostic);
        } else {
            self.ctx.diagnostic_with_suggestions(diagnostic, suggestions);
        }
    }

    /// Reports `RegExp(/a/)`.
    fn check_wrapped(&self, literal: &RegExpLiteral, flags_argument: Option<Cow<str>>) {
        let raw = self.ctx.source_range(literal.span);
        let pattern = literal.regex.pattern.text.as_str();
        // As written, which the parsed flags forget
        let literal_flags = &raw[raw.rfind('/').map_or(raw.len(), |at| at + 1)..];
        let Some(flags) = flags_argument else {
            let suggestions = self
                .can_fix_to(pattern, Some(literal_flags))
                .then(|| {
                    self.replace(
                        raw,
                        "Replace with an equivalent regular expression literal.".into(),
                    )
                })
                .into_iter()
                .collect();
            self.report(
                "Regular expression literal is unnecessarily wrapped within a 'RegExp' constructor.",
                suggestions,
            );
            return;
        };

        let mut suggestions = Vec::new();
        if self.can_fix_to(pattern, Some(&flags)) {
            suggestions.push(self.replace(
                &format!("/{pattern}/{flags}"),
                format!(
                    "Replace with an equivalent regular expression literal with flags '{flags}'."
                ),
            ));
        }
        let mut merged = String::new();
        for flag in literal_flags.chars().chain(flags.chars()) {
            if !merged.contains(flag) {
                merged.push(flag);
            }
        }
        let sorted = |flags: &str| {
            let mut flags = flags.chars().collect::<Vec<_>>();
            flags.sort_unstable();
            flags
        };
        // The flags of the literal were likely meant too
        if sorted(&merged) != sorted(&flags) && self.can_fix_to(pattern, Some(&merged)) {
            suggestions.push(self.replace(
                &format!("/{pattern}/{merged}"),
                format!("Replace with a regular expression literal with flags '{merged}'."),
            ));
        }
        self.report(
            "Use regular expression literal with flags instead of the 'RegExp' constructor.",
            suggestions,
        );
    }

    fn check(&self, config: Config) {
        let (first, second) = match self.arguments {
            [first] => (first, None),
            [first, second] => (first, Some(second)),
            _ => return,
        };
        let flags = match second {
            Some(second) => match self.text(second) {
                Some(flags) => Some(flags),
                None => return,
            },
            None => None,
        };
        if config.disallow_redundant_wrapping
            && let Some(literal) = literal_of(first)
        {
            self.check_wrapped(literal, flags);
            return;
        }
        let Some(pattern) = self.text(first) else { return };

        let can_fix = self.can_fix_to(&pattern, flags.as_deref()) && is_printable(&pattern);
        let mut suggestions = Vec::new();
        if can_fix {
            let pattern = if pattern.is_empty() { "(?:)".to_string() } else { escaped(&pattern) };
            let flags = flags.as_deref().unwrap_or_default();
            suggestions.push(self.replace(
                &format!("/{pattern}/{flags}"),
                "Replace with an equivalent regular expression literal.".into(),
            ));
        }
        self.report(
            "Use a regular expression literal instead of the 'RegExp' constructor.",
            suggestions,
        );
    }
}

impl Rule for PreferRegexLiterals {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        let version = ecma_version(ctx);
        let version = if version <= 5 { 5 } else { version.min(LATEST_ECMA_VERSION) };
        for reference in global_references(ctx, &CALL_OR_CONSTRUCT) {
            let (span, arguments) = match ctx.nodes().kind(reference.node) {
                AstKind::CallExpression(call) => (call.span, &call.arguments),
                AstKind::NewExpression(call) => (call.span, &call.arguments),
                _ => continue,
            };
            Call { span, arguments, ctx, version }.check(self.0);
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferRegexLiterals>();
}
