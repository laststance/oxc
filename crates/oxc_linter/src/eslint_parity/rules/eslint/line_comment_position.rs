use lazy_regex::{Lazy, Regex, RegexBuilder, lazy_regex};
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::eslint_blocks::javascript_regex,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct LineCommentPosition(Box<Settings>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
enum Config {
    /// Only where comments go.
    Position(Position),
    /// Where comments go, and which ones to leave alone.
    Object(ObjectConfig),
}

impl Default for Config {
    fn default() -> Self {
        Self::Position(Position::Above)
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Position {
    /// On the line above the code.
    #[default]
    Above,
    /// After the code on its line.
    Beside,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct ObjectConfig {
    /// Where comments go.
    position: Position,
    /// Comments that match this pattern are left alone.
    ignore_pattern: Option<String>,
    /// Old name of `applyDefaultIgnorePatterns`.
    apply_default_patterns: Option<bool>,
    /// Leave alone directives such as `eslint` and `falls through`.
    apply_default_ignore_patterns: Option<bool>,
}

/// The config with its pattern compiled.
#[derive(Debug, Clone)]
struct Settings {
    position: Position,
    ignore_pattern: Option<Regex>,
    ignore_directives: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self { position: Position::Above, ignore_pattern: None, ignore_directives: true }
    }
}

/// `COMMENTS_IGNORE_PATTERN` of the original, joined with its fall through pattern.
static DIRECTIVE: Lazy<Regex> = lazy_regex!(
    r"^[\s\x{feff}]*(?:eslint|jshint[\s\x{feff}]+|jslint[\s\x{feff}]+|istanbul[\s\x{feff}]+|globals?[\s\x{feff}]+|exported[\s\x{feff}]+|jscs|falls?[\s\x{feff}]?through)"
);

impl<'de> Deserialize<'de> for Settings {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let object = match Config::deserialize(deserializer)? {
            Config::Position(position) => ObjectConfig { position, ..ObjectConfig::default() },
            Config::Object(object) => object,
        };
        let ignore_pattern = object
            .ignore_pattern
            .filter(|pattern| !pattern.is_empty())
            .map(|pattern| RegexBuilder::new(&javascript_regex(&pattern)).build())
            .transpose()
            .map_err(serde::de::Error::custom)?;
        let ignore_directives = object
            .apply_default_ignore_patterns
            .or(object.apply_default_patterns)
            .unwrap_or(true);
        Ok(Self { position: object.position, ignore_pattern, ignore_directives })
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces where `//` comments go.
    ///
    /// ### Why is this bad?
    ///
    /// Mixed placement makes it unclear which code a comment is about.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const x = 1; // the count
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// // the count
    /// const x = 1;
    /// ```
    LineCommentPosition,
    eslint,
    style,
    tokens,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce position of line comments.",
);

impl Rule for LineCommentPosition {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Settings>>(value)
            .map(|settings| Self(Box::new(settings.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        let source_code = ctx.source_code();
        for comment in source_code.comments().iter().filter(|comment| comment.is_line()) {
            let value = source_code.text_of(comment.content_span());
            if (self.0.ignore_directives && DIRECTIVE.is_match(value))
                || self.0.ignore_pattern.as_ref().is_some_and(|pattern| pattern.is_match(value))
            {
                continue;
            }
            let is_beside = source_code
                .token_or_comment_before(comment.span.start)
                .is_some_and(|before| source_code.is_same_line(before.end, comment.span.start));
            let message = match self.0.position {
                Position::Above if is_beside => "Expected comment to be above code.",
                Position::Beside if !is_beside => "Expected comment to be beside code.",
                _ => continue,
            };
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(comment.span));
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<LineCommentPosition>();
}
