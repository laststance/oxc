use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::ArrowFunctionBody};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct ImplicitArrowLinebreak(Mode);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Mode {
    /// The body starts on the line of the arrow.
    #[default]
    Beside,
    /// The body starts on the next line.
    Below,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces where the body of an arrow function without braces goes.
    ///
    /// ### Why is this bad?
    ///
    /// Mixed placement makes the body of an arrow harder to find.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// (foo) =>
    ///   bar;
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// (foo) => bar;
    /// ```
    ImplicitArrowLinebreak,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Mode,
    version = "1.100.0",
    short_description = "Enforce the location of arrow function bodies.",
);

impl Rule for ImplicitArrowLinebreak {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Mode>>(value).map(|mode| Self(mode.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::ArrowFunctionExpression(function) = node.kind() else { return };
        if matches!(function.body, ArrowFunctionBody::FunctionBody(_)) {
            return;
        }
        let source_code = ctx.source_code();
        // Parentheses around the body belong to it
        let mut arrow = source_code.token_before(function.body.span().start);
        while let Some(token) = arrow.filter(|token| token.kind() == Kind::LParen) {
            arrow = source_code.token_before(token.start());
        }
        let Some(arrow) = arrow else { return };
        let Some(first) = source_code.token_after(arrow.end()) else { return };
        let same_line = source_code.is_same_line(arrow.end(), first.start());

        if same_line && self.0 == Mode::Below {
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn("Expected a linebreak before this expression.")
                    .with_label(first.span()),
                |fixer| fixer.insert_text_before_range(first.span(), "\n"),
            );
        } else if !same_line && self.0 == Mode::Beside {
            let diagnostic = OxcDiagnostic::warn("Expected no linebreak before this expression.")
                .with_label(first.span());
            if source_code.comments_exist_between(arrow.end(), first.start()) {
                ctx.diagnostic(diagnostic);
            } else {
                let gap = Span::new(arrow.end(), first.start());
                ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(gap, " "));
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ImplicitArrowLinebreak>();
}
