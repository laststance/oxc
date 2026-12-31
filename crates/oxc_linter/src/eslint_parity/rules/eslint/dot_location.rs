use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{eslint_tokens::is_decimal_integer, estree_nodes::member_expression},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct DotLocation(Mode);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Mode {
    /// The dot ends the line of the object.
    #[default]
    Object,
    /// The dot starts the line of the property.
    Property,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces on which line the dot of a member expression goes.
    ///
    /// ### Why is this bad?
    ///
    /// Mixed styles make chains harder to read and can hide a missing semicolon.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// foo
    ///   .bar();
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// foo.
    ///   bar();
    /// ```
    DotLocation,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Mode,
    version = "1.100.0",
    short_description = "Enforce consistent newlines before and after dots.",
);

impl Rule for DotLocation {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Mode>>(value).map(|mode| Self(mode.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if !matches!(
            node.kind(),
            AstKind::StaticMemberExpression(_)
                | AstKind::PrivateFieldExpression(_)
                | AstKind::TSQualifiedName(_)
        ) {
            return;
        }
        let Some(member) = member_expression(node, ctx) else { return };
        if member.computed {
            return;
        }
        let source_code = ctx.source_code();
        let Some(dot) = source_code.token_before(member.property.start) else { return };
        let dot_text = source_code.value(dot);

        if self.0 == Mode::Object {
            let Some(before) = source_code.token_before(dot.start()) else { return };
            if source_code.is_same_line(before.end(), dot.start()) {
                return;
            }
            // `5\n.toString()` needs a space, or the dot turns into a decimal point
            let space = if dot_text.starts_with('.')
                && before.kind().is_number()
                && is_decimal_integer(source_code.value(before))
            {
                " "
            } else {
                ""
            };
            let between = source_code.text_of(Span::new(before.end(), dot.start()));
            let text = format!("{space}{dot_text}{between}");
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn("Expected dot to be on same line as object.")
                    .with_label(dot.span()),
                |fixer| fixer.replace(Span::new(before.end(), dot.end()), text),
            );
        } else if !source_code.is_same_line(dot.end(), member.property.start) {
            let between = source_code.text_of(Span::new(dot.end(), member.property.start));
            let text = format!("{between}{dot_text}");
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn("Expected dot to be on same line as property.")
                    .with_label(dot.span()),
                |fixer| fixer.replace(Span::new(dot.start(), member.property.start), text),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<DotLocation>();
}
