use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{
        source_code::is_whitespace,
        utils::ecma_regex::{EcmaRegex, deserialize_pattern},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct DefaultCase(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// A comment that matches this regular expression stands for the `default` clause.
    /// Without it, the comment has to say `no default`.
    #[serde(deserialize_with = "deserialize_pattern")]
    #[schemars(with = "Option<String>")]
    comment_pattern: Option<EcmaRegex>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a `default` clause in every `switch` statement, or a comment that says why there
    /// is none.
    ///
    /// ### Why is this bad?
    ///
    /// Without `default`, a reader cannot tell whether a value was forgotten or left out on purpose.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// switch (a) {
    ///   case 1:
    ///     break;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// switch (a) {
    ///   case 1:
    ///     break;
    ///   // no default
    /// }
    /// ```
    DefaultCase,
    eslint,
    restriction,
    tokens,
    config = Config,
    version = "1.100.0",
    short_description = "Require `default` cases in `switch` statements.",
);

impl Rule for DefaultCase {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::SwitchStatement(statement) = node.kind() else { return };
        let Some(last) = statement.cases.last() else { return };
        if statement.cases.iter().any(|case| case.test.is_none()) {
            return;
        }
        let source_code = ctx.source_code();
        // Only the comment right before the closing brace counts
        let is_excused = source_code.comments_after(last.span.end).last().is_some_and(|comment| {
            let text = ctx.source_range(comment.content_span()).trim_matches(is_whitespace);
            match &self.0.comment_pattern {
                Some(pattern) => pattern.is_match(text),
                None => text.eq_ignore_ascii_case("no default"),
            }
        });
        if is_excused {
            return;
        }
        // The `)` after the value that the statement switches on
        let Some(paren) = source_code
            .find_token_before(statement.cases[0].span.start, |token| token.kind() == Kind::RParen)
        else {
            return;
        };
        ctx.diagnostic(
            OxcDiagnostic::warn("Expected a default case.")
                .with_label(Span::new(statement.span().start, paren.end())),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<DefaultCase>();
}
