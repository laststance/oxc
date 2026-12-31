use lazy_regex::Lazy;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        ecma_regex::{EcmaRegex, deserialize_pattern},
        estree_nodes::nodes_at,
        js_text::js_trim,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Comments whose text matches are allowed.
    #[serde(deserialize_with = "deserialize_pattern")]
    ignore_pattern: Option<EcmaRegex>,
}

/// The shape of the options for the config schema.
#[derive(JsonSchema)]
#[schemars(rename = "NoInlineComments", rename_all = "camelCase", deny_unknown_fields)]
#[expect(dead_code, reason = "only the schema reads it")]
pub struct ConfigSchema {
    ignore_pattern: Option<String>,
}

#[derive(Debug, Default, Clone)]
pub struct NoInlineComments(Box<Config>);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a comment on the same line as code.
    ///
    /// ### Why is this bad?
    ///
    /// Such comments are easy to miss and make lines long.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// var a = 1; // one
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// // one
    /// var a = 1;
    /// ```
    NoInlineComments,
    eslint,
    pedantic,
    tokens,
    config = ConfigSchema,
    version = "1.100.0",
    short_description = "Disallow inline comments after code.",
);

/// `ESLINT_DIRECTIVE_PATTERN` for block comments.
static DIRECTIVE: Lazy<EcmaRegex> =
    Lazy::new(|| EcmaRegex::new(r"^(?:eslint[- ]|(?:globals?|exported) )", "u").unwrap());

impl Rule for NoInlineComments {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext) {
        let source_code = ctx.source_code();
        // Comments with code on a side, and whether only the braces of JSX can be around them
        let mut inline = Vec::new();
        for comment in source_code.comments() {
            let span = comment.span;
            let first_line = source_code.line_span(source_code.line_of(span.start));
            let last_line = source_code.line_span(source_code.line_of(span.end));
            let preamble = js_trim(ctx.source_range(Span::new(first_line.start, span.start)));
            let postamble = js_trim(ctx.source_range(Span::new(span.end, last_line.end)));
            if preamble.is_empty() && postamble.is_empty() {
                continue;
            }
            let value = ctx.source_range(comment.content_span());
            if self.0.ignore_pattern.as_ref().is_some_and(|pattern| pattern.is_match(value)) {
                continue;
            }
            let text = js_trim(value);
            let is_directive = if comment.is_line() {
                text.starts_with("eslint-")
            } else {
                DIRECTIVE.is_match(text)
            };
            let in_braces = matches!(preamble, "" | "{") && matches!(postamble, "" | "}");
            inline.push((span, in_braces, is_directive));
        }

        // `{/* comment */}` is the way to write a comment in JSX
        let offsets: Vec<u32> = inline
            .iter()
            .filter(|(_, in_braces, _)| *in_braces)
            .map(|(span, ..)| span.start)
            .collect();
        let mut around = nodes_at(ctx, &offsets).into_iter();
        for (span, in_braces, is_directive) in inline {
            let is_in_empty_braces = in_braces
                && around
                    .next()
                    .flatten()
                    .is_some_and(|node| matches!(node.kind(), AstKind::JSXEmptyExpression(_)));
            if is_in_empty_braces || is_directive {
                continue;
            }
            ctx.diagnostic(
                OxcDiagnostic::warn("Unexpected comment inline with code.").with_label(span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoInlineComments>();
}
