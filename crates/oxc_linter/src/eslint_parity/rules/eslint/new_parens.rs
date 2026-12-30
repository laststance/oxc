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
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NewParens(Mode);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Mode {
    /// Require `()` after a constructor without arguments.
    #[default]
    Always,
    /// Disallow it.
    Never,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces or disallows `()` when a constructor gets no arguments.
    ///
    /// ### Why is this bad?
    ///
    /// Without `()` it is unclear how far the `new` expression reaches.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// const person = new Person;
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const person = new Person();
    /// ```
    NewParens,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Mode,
    version = "1.100.0",
    short_description =
        "Enforce or disallow parentheses when invoking a constructor with no arguments.",
);

impl Rule for NewParens {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Mode>>(value).map(|mode| Self(mode.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::NewExpression(expression) = node.kind() else { return };
        // Arguments need parentheses anyway
        if !expression.arguments.is_empty() {
            return;
        }
        let source_code = ctx.source_code();
        let tokens = source_code.tokens_in(expression.span);
        // The `()` belong to this `new`, not to a `new` or a call inside it
        let parens = match tokens {
            [.., open, close]
                if close.kind() == Kind::RParen
                    && open.kind() == Kind::LParen
                    && expression.callee.without_parentheses().span().end < expression.span.end =>
            {
                Some((open.span(), close.span()))
            }
            _ => None,
        };
        match (self.0, parens) {
            (Mode::Always, None) => ctx.diagnostic_with_fix(
                OxcDiagnostic::warn("Missing '()' invoking a constructor.")
                    .with_label(expression.span),
                |fixer| fixer.insert_text_after_range(expression.span, "()"),
            ),
            (Mode::Never, Some((open, close))) => {
                let text = format!(
                    "({}{}{})",
                    source_code.text_of(Span::new(expression.span.start, open.start)),
                    source_code.text_of(Span::new(open.end, close.start)),
                    source_code.text_of(Span::new(close.end, expression.span.end)),
                );
                ctx.diagnostic_with_fix(
                    OxcDiagnostic::warn(
                        "Unnecessary '()' invoking a constructor with no arguments.",
                    )
                    .with_label(expression.span),
                    |fixer| fixer.replace(expression.span, text),
                );
            }
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NewParens>();
}
