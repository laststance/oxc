use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::source_code::is_whitespace,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct ObjectPropertyNewline(Config);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Config {
    /// Allow all properties on one line.
    allow_all_properties_on_same_line: bool,
    /// Old name of `allowAllPropertiesOnSameLine`.
    allow_multiple_properties_per_line: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires each property of an object literal on its own line.
    ///
    /// ### Why is this bad?
    ///
    /// One property per line makes objects easier to scan and diffs smaller.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// const obj = { foo: "foo", bar: "bar" };
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const obj = {
    ///   foo: "foo",
    ///   bar: "bar",
    /// };
    /// ```
    ObjectPropertyNewline,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce placing object properties on separate lines.",
);

impl Rule for ObjectPropertyNewline {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::ObjectExpression(object) = node.kind() else { return };
        let [first, .., last] = object.properties.as_slice() else { return };
        let source_code = ctx.source_code();
        let allow_same_line = self.0.allow_all_properties_on_same_line
            || self.0.allow_multiple_properties_per_line;
        // The original compares the end of the first token with the start of the last one
        if allow_same_line
            && let Some(start) = source_code.first_token(first.span())
            && let Some(end) = source_code.last_token(last.span())
            && source_code.is_same_line(start.end(), end.start())
        {
            return;
        }
        let message = if allow_same_line {
            "Object properties must go on a new line if they aren't all on the same line."
        } else {
            "Object properties must go on a new line."
        };
        for pair in object.properties.windows(2) {
            let (Some(previous), Some(current)) = (
                source_code.last_token(pair[0].span()),
                source_code.first_token(pair[1].span()),
            ) else {
                continue;
            };
            if !source_code.is_same_line(previous.end(), current.start()) {
                continue;
            }
            let diagnostic = OxcDiagnostic::warn(message).with_label(current.span());
            let Some(comma) = source_code.token_before(current.start()) else { continue };
            let gap = Span::new(comma.end(), current.start());
            // A comment between them must stay
            if source_code.text_of(gap).chars().all(is_whitespace) {
                ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(gap, "\n"));
            } else {
                ctx.diagnostic(diagnostic);
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ObjectPropertyNewline>();
}
