use schemars::JsonSchema;
use serde::Deserialize;

use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{
        source_code::is_whitespace,
        utils::{
            comments::is_directive_comment,
            ecma_regex::{EcmaRegex, escape_pattern},
            js_text::contains_ignoring_case,
        },
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Clone)]
pub struct NoWarningComments(Box<Terms>);

/// Each term with the pattern that finds it.
type Terms = Vec<(String, EcmaRegex)>;

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Words that a comment must not have. Upper and lower case are the same.
    terms: Vec<String>,
    /// Where in the comment to look for them.
    location: Location,
    /// Characters to skip at the start of a comment, such as `*`.
    decoration: Vec<String>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Location {
    #[default]
    Start,
    Anywhere,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            terms: ["todo", "fixme", "xxx"].map(str::to_string).to_vec(),
            location: Location::Start,
            decoration: vec![],
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports comments with a word such as `TODO` or `FIXME`.
    ///
    /// ### Why is this bad?
    ///
    /// These words mark work that is not finished. The rule keeps it from being forgotten.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// // TODO: handle errors
    /// load();
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// // Errors go to the global handler
    /// load();
    /// ```
    NoWarningComments,
    eslint,
    pedantic,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow specified warning terms in comments.",
);

/// Most UTF-16 units of the comment that a message shows.
const CHAR_LIMIT: usize = 40;

fn is_word_char(char: char) -> bool {
    char.is_ascii_alphanumeric() || char == '_'
}

impl Config {
    fn compile(self) -> Result<Terms, String> {
        let decoration = escape_pattern(&self.decoration.concat());
        self.terms
            .into_iter()
            .map(|term| {
                let prefix = if self.location == Location::Start {
                    format!(r"^[\s{decoration}]*")
                } else if term.starts_with(is_word_char) {
                    r"\b".to_string()
                } else {
                    String::new()
                };
                let suffix = if term.ends_with(is_word_char) { r"\b" } else { "" };
                let pattern = format!("{prefix}{}{suffix}", escape_pattern(&term));
                EcmaRegex::new(&pattern, "iu").map(|regex| (term, regex))
            })
            .collect()
    }
}

impl Default for NoWarningComments {
    fn default() -> Self {
        // The default words are plain letters
        Self(Box::new(Config::default().compile().unwrap_or_default()))
    }
}

/// Start of the comment on one line, cut after the last word that fits.
fn shorten(comment: &str) -> String {
    let mut shown = String::new();
    let mut length = 0;
    for word in comment.trim_matches(is_whitespace).split(is_whitespace) {
        // Several spaces count as one
        if word.is_empty() {
            continue;
        }
        let space = usize::from(length > 0);
        length += space + word.encode_utf16().count();
        if length > CHAR_LIMIT {
            return shown + "...";
        }
        if space > 0 {
            shown.push(' ');
        }
        shown.push_str(word);
    }
    shown
}

/// Whether the comment sets up this rule, such as `/* eslint no-warning-comments: 0 */`.
fn names_this_rule(comment: &str) -> bool {
    const NAME: &str = "no-warning-comments";
    comment.match_indices(NAME).any(|(at, _)| {
        !comment[..at].ends_with(is_word_char)
            && !comment[at + NAME.len()..].starts_with(is_word_char)
    })
}

impl Rule for NoWarningComments {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let config = serde_json::from_value::<DefaultRuleConfig<Config>>(value)?.into_inner();
        config.compile().map(|terms| Self(Box::new(terms))).map_err(serde::de::Error::custom)
    }

    fn run_once(&self, ctx: &LintContext) {
        for comment in ctx.comments() {
            let text = ctx.source_range(comment.content_span());
            if is_directive_comment(comment, text) && names_this_rule(text) {
                continue;
            }
            // Most comments have none of the words, which is faster to find out without the pattern
            let may_have = |term: &str| {
                !text.is_ascii() || !term.is_ascii() || contains_ignoring_case(text, term)
            };
            let found =
                self.0.iter().filter(|(term, regex)| may_have(term) && regex.is_match(text));
            for (term, _) in found {
                ctx.diagnostic(
                    OxcDiagnostic::warn(format!(
                        "Unexpected '{term}' comment: '{}'.",
                        shorten(text)
                    ))
                    .with_label(comment.span),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoWarningComments>();
}
