use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    AstNode,
    context::LintContext,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct TemplateTagSpacing(Mode);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Mode {
    /// Require space between a tag and its template.
    Always,
    /// Disallow space between them.
    #[default]
    Never,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces spacing between a template tag and its template literal.
    ///
    /// ### Why is this bad?
    ///
    /// A space there hides that the tag is called with the template.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// func `hello`;
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// func`hello`;
    /// ```
    TemplateTagSpacing,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Mode,
    version = "1.100.0",
    short_description = "Require or disallow spacing between template tags and their literals.",
);

impl Rule for TemplateTagSpacing {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Mode>>(value).map(|mode| Self(mode.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::TaggedTemplateExpression(expression) = node.kind() else { return };
        let source_code = ctx.source_code();
        let quasi = expression.quasi.span;
        let (Some(tag), Some(literal)) =
            (source_code.token_before(quasi.start), source_code.first_token(quasi))
        else {
            return;
        };
        let gap = Span::new(tag.end(), literal.start());
        let has_whitespace = source_code.is_space_between(gap.start, gap.end);

        if self.0 == Mode::Never && has_whitespace {
            let diagnostic =
                OxcDiagnostic::warn("Unexpected space between template tag and template literal.")
                    .with_label(gap);
            let comments = source_code.comments_in(gap);
            // Joining the lines would comment out the template
            if comments.iter().any(|comment| comment.is_line()) {
                ctx.diagnostic(diagnostic);
            } else {
                let kept: String =
                    comments.iter().map(|comment| source_code.text_of(comment.span)).collect();
                ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(gap, kept));
            }
        } else if self.0 == Mode::Always && !has_whitespace {
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn("Missing space between template tag and template literal.")
                    .with_label(Span::new(expression.span.start, literal.start())),
                |fixer| fixer.insert_text_after_range(tag.span(), " "),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<TemplateTagSpacing>();
}
