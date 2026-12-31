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

/// `text.slice(from, to)` of JavaScript, which counts UTF-16 units.
fn slice(text: &str, from: usize, to: usize) -> String {
    let units: Vec<u16> = text.encode_utf16().collect();
    let to = to.min(units.len());
    from_units(units[from.min(to)..to].iter().copied())
}

/// A character of the text that the rule looks for.
struct Found<'c> {
    /// Its line, counted from the first line of the text.
    line: usize,
    /// Its place in that line of the text, in UTF-16 units.
    index: usize,
    /// Its offset in the file.
    offset: u32,
    entity: &'c str,
}

impl NoUnescapedEntities {
    /// Reports one character, with a suggestion for each alternative.
    fn report(found: &Found, alternatives: Option<&[&str]>, text: &JSXText, ctx: &LintContext) {
        let entity = found.entity;
        let at = Span::empty(found.offset);
        let Some(alternatives) = alternatives else {
            let message = format!("HTML entity, `{entity}` , must be escaped.");
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(at));
            return;
        };
        let listed: Vec<String> = alternatives.iter().map(|alt| format!("`{alt}`")).collect();
        let message = format!("`{entity}` can be escaped with {}.", listed.join(", "));
        let raw = ctx.source_range(text.span);
        let fixer = RuleFixer::new(FixKind::Suggestion, ctx);
        let suggestions = alternatives.iter().map(|alt| {
            // The original counts the lines of the text at `\n` alone, also if other breaks occur
            let lines = raw.split('\n').enumerate().map(|(number, line)| {
                if number == found.line {
                    let before = slice(line, 0, found.index);
                    let after = slice(line, found.index + 1, usize::MAX);
                    format!("{before}{alt}{after}")
                } else {
                    line.to_string()
                }
            });
            fixer
                .replace(text.span, lines.collect::<Vec<_>>().join("\n"))
                .with_message(format!("Replace with `{alt}`."))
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
            let find = |entity: &str, alternatives: Option<&[&str]>| {
                let mut wanted = entity.encode_utf16();
                // Only a single unit can equal one
                let (Some(unit), None) = (wanted.next(), wanted.next()) else { return };
                for (index, (offset, found)) in units.iter().enumerate() {
                    if *found == unit {
                        let found =
                            Found { line: number - first_line, index, offset: *offset, entity };
                        Self::report(&found, alternatives, text, ctx);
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
