use std::sync::LazyLock;

use schemars::JsonSchema;
use serde::Deserialize;

use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        comments::is_tool_comment,
        ecma_regex::{EcmaRegex, deserialize_pattern},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct LineCommentPosition(Box<ObjectConfig>);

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
    #[serde(deserialize_with = "deserialize_pattern")]
    #[schemars(with = "Option<String>")]
    ignore_pattern: Option<EcmaRegex>,
    /// Old name of `applyDefaultIgnorePatterns`.
    apply_default_patterns: Option<bool>,
    /// Leave alone directives such as `eslint` and `falls through`.
    apply_default_ignore_patterns: Option<bool>,
}

static FALL_THROUGH: LazyLock<EcmaRegex> =
    LazyLock::new(|| EcmaRegex::new(r"^\s*falls?\s?through", "u").unwrap());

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
        let config = serde_json::from_value::<DefaultRuleConfig<Config>>(value)?.into_inner();
        Ok(Self(Box::new(match config {
            Config::Position(position) => ObjectConfig { position, ..ObjectConfig::default() },
            Config::Object(object) => object,
        })))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        let config = &*self.0;
        let ignores_directives =
            config.apply_default_ignore_patterns.or(config.apply_default_patterns).unwrap_or(true);
        let source_code = ctx.source_code();
        for comment in source_code.comments().iter().filter(|comment| comment.is_line()) {
            let value = source_code.text_of(comment.content_span());
            if (ignores_directives && (is_tool_comment(value) || FALL_THROUGH.is_match(value)))
                || config.ignore_pattern.as_ref().is_some_and(|pattern| pattern.is_match(value))
            {
                continue;
            }
            let is_beside = source_code
                .token_or_comment_before(comment.span.start)
                .is_some_and(|before| source_code.is_same_line(before.end, comment.span.start));
            let message = match config.position {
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
