use std::cell::OnceCell;

use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::JSXText};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{SourceCode, utils::js_text::from_units},
    fixer::RuleFixer,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoUnescapedEntities(Box<Config>);

/// One entry of `forbid`.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
enum Entity {
    Char(String),
    WithAlternatives {
        #[serde(default)]
        char: Option<String>,
        #[serde(default)]
        alternatives: Option<Vec<String>>,
    },
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct Config {
    /// The characters to report, instead of the default ones.
    forbid: Option<Vec<Entity>>,
}

/// The characters that are reported without the option, and what they can be written as.
const DEFAULTS: [(char, &[&str]); 4] = [
    ('>', &["&gt;"]),
    ('"', &["&quot;", "&ldquo;", "&#34;", "&rdquo;"]),
    ('\'', &["&apos;", "&lsquo;", "&#39;", "&rsquo;"]),
    ('}', &["&#125;"]),
];

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows characters in JSX text that look like a mistake in the markup.
    ///
    /// ### Why is this bad?
    ///
    /// A `>` or `}` in text often means that a tag or a brace is wrong.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <div> > </div>
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <div> &gt; </div>
    /// ```
    NoUnescapedEntities,
    react,
    pedantic,
    tokens,
    suggestion,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow unescaped HTML entities in JSX text.",
);

/// The line of a text that the suggestions change.
///
/// One line can have thousands of reports, so a report only copies the text and never counts its units again.
struct Line<'t> {
    text: &'t str,
    /// The character that each UTF-16 unit belongs to, with its offset in the text.
    units: Vec<(usize, char)>,
    end: usize,
}

impl<'t> Line<'t> {
    /// @param `number` - The original counts lines at `\n` alone here, also if other breaks occur. So this can be
    /// another line than the reported one, or none.
    fn new(text: &'t str, number: usize) -> Option<Self> {
        let start = match number.checked_sub(1) {
            Some(before) => text.match_indices('\n').nth(before)?.0 + 1,
            None => 0,
        };
        let line = text[start..].split('\n').next()?;
        let units = line
            .char_indices()
            .flat_map(|(at, char)| std::iter::repeat_n((start + at, char), char.len_utf16()));
        Some(Self { text, units: units.collect(), end: start + line.len() })
    }

    /// The text after `line.slice(0, index) + alternative + line.slice(index + 1)`.
    fn replace(&self, index: usize, alternative: &str) -> String {
        let Some(&(at, char)) = self.units.get(index) else {
            return [&self.text[..self.end], alternative, &self.text[self.end..]].concat();
        };
        // The half of an emoji that stays, as `from_units` writes it
        let mut units = [0; 2];
        let half = |unit: u16| from_units([unit]);
        let (left, right) = match char.encode_utf16(&mut units) {
            [high, _] if index > 0 && self.units[index - 1].0 == at => (half(*high), String::new()),
            [_, low] => (String::new(), half(*low)),
            _ => (String::new(), String::new()),
        };
        let after = &self.text[at + char.len_utf8()..];
        [&self.text[..at], &left, alternative, &right, after].concat()
    }
}

/// A character of the text that the rule looks for.
struct Found<'c> {
    /// Its place in that line of the text, in UTF-16 units.
    index: usize,
    /// Its offset in the file.
    offset: u32,
    entity: &'c str,
}

impl NoUnescapedEntities {
    /// Reports one character, with a suggestion for each alternative.
    ///
    /// @param `line` - The line with the character, if the text has it for the original.
    fn report(
        found: &Found,
        alternatives: Option<&[&str]>,
        line: Option<&Line>,
        text: &JSXText,
        ctx: &LintContext,
    ) {
        let entity = found.entity;
        let at = Span::empty(found.offset);
        let Some(alternatives) = alternatives else {
            let message = format!("HTML entity, `{entity}` , must be escaped.");
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(at));
            return;
        };
        let listed: Vec<String> = alternatives.iter().map(|alt| format!("`{alt}`")).collect();
        let message = format!("`{entity}` can be escaped with {}.", listed.join(", "));
        let fixer = RuleFixer::new(FixKind::Suggestion, ctx);
        let suggestions = alternatives.iter().map(|alt| {
            let fixed = line.map_or_else(
                || ctx.source_range(text.span).to_string(),
                |line| line.replace(found.index, alt),
            );
            fixer.replace(text.span, fixed).with_message(format!("Replace with `{alt}`."))
        });
        ctx.diagnostic_with_suggestions(OxcDiagnostic::warn(message).with_label(at), suggestions);
    }

    /// `reportInvalidEntity`: looks at the text line by line, and there for one entity at a time.
    fn check(&self, text: &JSXText, source_code: &SourceCode, ctx: &LintContext) {
        let first_line = source_code.line_of(text.span.start);
        for number in first_line..=source_code.line_of(text.span.end) {
            let line = source_code.line_span(number);
            let start = line.start.max(text.span.start);
            let end = line.end.min(text.span.end);
            if start >= end {
                continue;
            }
            // The UTF-16 units of the part of the line that the text covers, with their offsets
            let mut units = vec![];
            for (offset, char) in source_code.text_of(Span::new(start, end)).char_indices() {
                let offset = start + u32::try_from(offset).unwrap_or_default();
                units.extend(char.encode_utf16(&mut [0; 2]).iter().map(|unit| (offset, *unit)));
            }
            let line = OnceCell::new();
            let find = |entity: &str, alternatives: Option<&[&str]>| {
                let mut wanted = entity.encode_utf16();
                // Only a single unit can equal one
                let (Some(unit), None) = (wanted.next(), wanted.next()) else { return };
                for (index, (offset, found)) in units.iter().enumerate() {
                    if *found == unit {
                        let raw = ctx.source_range(text.span);
                        let line = line.get_or_init(|| Line::new(raw, number - first_line));
                        let found = Found { index, offset: *offset, entity };
                        Self::report(&found, alternatives, line.as_ref(), text, ctx);
                    }
                }
            };
            let Some(forbid) = &self.0.forbid else {
                for (char, alternatives) in DEFAULTS {
                    find(char.encode_utf8(&mut [0; 4]), Some(alternatives));
                }
                continue;
            };
            for entry in forbid {
                match entry {
                    Entity::Char(entity) => find(entity, None),
                    // Without alternatives the original crashes
                    Entity::WithAlternatives { char: Some(entity), alternatives: Some(alts) } => {
                        let alts: Vec<&str> = alts.iter().map(String::as_str).collect();
                        find(entity, Some(&alts));
                    }
                    Entity::WithAlternatives { .. } => {}
                }
            }
        }
    }
}

impl Rule for NoUnescapedEntities {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXText(text) = node.kind() else { return };
        self.check(text, &ctx.source_code(), ctx);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnescapedEntities>();
}
