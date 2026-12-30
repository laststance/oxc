use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct RestSpreadSpacing(Mode);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Mode {
    /// Require a space after `...`.
    Always,
    /// Disallow spaces after `...`.
    #[default]
    Never,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces spacing between rest and spread operators and their expressions.
    ///
    /// ### Why is this bad?
    ///
    /// Mixed spacing after `...` makes code harder to scan.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// fn(... args);
    /// [... arr, 4, 5, 6];
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// fn(...args);
    /// [...arr, 4, 5, 6];
    /// ```
    RestSpreadSpacing,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Mode,
    version = "1.100.0",
    short_description = "Enforce spacing between rest and spread operators and their expressions.",
);

impl Rule for RestSpreadSpacing {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Mode>>(value).map(|mode| Self(mode.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let (span, kind) = match node.kind() {
            AstKind::SpreadElement(spread) => (spread.span, "spread"),
            AstKind::BindingRestElement(rest) => (rest.span, "rest"),
            AstKind::AssignmentTargetRest(rest) => (rest.span(), "rest"),
            _ => return,
        };
        let source_code = ctx.source_code();
        let Some(operator) = source_code.first_token(span) else { return };
        let Some(next) = source_code.token_after(operator.end()) else { return };
        // ESLint names the object forms after properties
        let in_object = matches!(
            ctx.nodes().parent_kind(node.id()),
            AstKind::ObjectExpression(_)
                | AstKind::ObjectPattern(_)
                | AstKind::ObjectAssignmentTarget(_)
        );
        let kind = if in_object { format!("{kind} property") } else { kind.to_string() };
        let gap = Span::new(operator.end(), next.start());
        let has_space = source_code.is_space_between(gap.start, gap.end);

        match self.0 {
            Mode::Always if !has_space => {
                ctx.diagnostic_with_fix(
                    OxcDiagnostic::warn(format!("Expected whitespace after {kind} operator."))
                        .with_label(operator.span()),
                    // The original drops a comment that sits in the gap
                    |fixer| fixer.replace(gap, " "),
                );
            }
            Mode::Never if has_space => {
                ctx.diagnostic_with_fix(
                    OxcDiagnostic::warn(format!("Unexpected whitespace after {kind} operator."))
                        .with_label(gap),
                    |fixer| fixer.delete_range(gap),
                );
            }
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<RestSpreadSpacing>();
}
