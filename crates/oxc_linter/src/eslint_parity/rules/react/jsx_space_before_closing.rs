use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Token;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct JsxSpaceBeforeClosing(Mode);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Mode {
    /// Require a space before `/>`.
    #[default]
    Always,
    /// Disallow a space before `/>`.
    Never,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces or disallows a space before the closing bracket of a self-closing element.
    ///
    /// ### Why is this bad?
    ///
    /// Mixed spacing before `/>` is inconsistent.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```jsx
    /// <Hello/>;
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <Hello />;
    /// ```
    JsxSpaceBeforeClosing,
    react,
    style,
    tokens,
    fix = fix,
    config = Mode,
    version = "1.100.0",
    short_description = "Enforce spacing before the closing bracket of a self-closing element.",
);

impl Rule for JsxSpaceBeforeClosing {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Mode>>(value).map(|mode| Self(mode.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXElement(element) = node.kind() else { return };
        if element.closing_element.is_some() {
            return;
        }
        let opening = &element.opening_element;
        // Type arguments are skipped, so with them the token after the name is `<`
        let before = opening.attributes.last().map_or_else(|| opening.name.span(), GetSpan::span);
        let source_code = ctx.source_code();
        let Some(slash) = source_code.token_after(before.end) else { return };
        if !source_code.is_same_line(before.end, slash.start()) {
            return;
        }
        let has_space = source_code.is_space_between(before.end, slash.start());

        match self.0 {
            Mode::Always if !has_space => ctx.diagnostic_with_fix(
                OxcDiagnostic::warn("A space is required before closing bracket")
                    .with_label(slash.span()),
                |fixer| fixer.insert_text_before_range(slash.span(), " "),
            ),
            Mode::Never if has_space => {
                let from = source_code.token_before(slash.start()).map_or(before.end, Token::end);
                ctx.diagnostic_with_fix(
                    OxcDiagnostic::warn("A space is forbidden before closing bracket")
                        .with_label(slash.span()),
                    |fixer| fixer.delete_range(Span::new(from, slash.start())),
                );
            }
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxSpaceBeforeClosing>();
}
