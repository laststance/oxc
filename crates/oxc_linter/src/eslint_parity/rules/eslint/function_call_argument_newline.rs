use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::Argument};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct FunctionCallArgumentNewline(Mode);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Mode {
    /// A line break between all arguments.
    #[default]
    Always,
    /// No line breaks between arguments.
    Never,
    /// The first two arguments decide for the rest.
    Consistent,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces line breaks between the arguments of a call.
    ///
    /// ### Why is this bad?
    ///
    /// Mixed layouts make it harder to count and compare arguments.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// foo("one", "two");
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// foo("one",
    ///   "two");
    /// ```
    /// <!-- oxfmt-ignore-end -->
    FunctionCallArgumentNewline,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Mode,
    version = "1.100.0",
    short_description = "Enforce line breaks between arguments of a function call.",
);

/// The span of an argument without the parentheses around it, which ESTree does not count.
fn inner_span(argument: &Argument<'_>) -> Span {
    argument
        .as_expression()
        .map_or_else(|| argument.span(), |expression| expression.without_parentheses().span())
}

impl Rule for FunctionCallArgumentNewline {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Mode>>(value).map(|mode| Self(mode.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let arguments = match node.kind() {
            AstKind::CallExpression(call) => &call.arguments,
            AstKind::NewExpression(new) => &new.arguments,
            _ => return,
        };
        if arguments.len() < 2 {
            return;
        }
        let source_code = ctx.source_code();
        // The last token of one argument and the first of the next
        let edges = |index: usize| {
            Some((
                source_code.last_token(inner_span(&arguments[index - 1]))?,
                source_code.first_token(inner_span(&arguments[index]))?,
            ))
        };
        // Whether a line break between arguments is wanted
        let wanted = match self.0 {
            Mode::Always => true,
            Mode::Never => false,
            Mode::Consistent => edges(1)
                .is_some_and(|(last, first)| !source_code.is_same_line(last.end(), first.start())),
        };

        for index in 1..arguments.len() {
            let Some((last, first)) = edges(index) else { continue };
            if source_code.is_same_line(last.end(), first.start()) != wanted {
                continue;
            }
            let Some(before) = source_code.token_or_comment_before(first.start()) else { continue };
            let gap = Span::new(before.end, first.start());
            let (message, text) = if wanted {
                ("There should be a line break after this argument.", "\n")
            } else {
                ("There should be no line break here.", " ")
            };
            let diagnostic = OxcDiagnostic::warn(message).with_label(gap);
            // Joining a line comment would swallow the argument
            if source_code.comments_in(before).iter().any(|comment| comment.is_line()) {
                ctx.diagnostic(diagnostic);
            } else {
                ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(gap, text));
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<FunctionCallArgumentNewline>();
}
