use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct OneVarDeclarationPerLine(Mode);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Mode {
    /// Every declarator goes on its own line.
    Always,
    /// Only declarators next to an initialized one do.
    #[default]
    Initializations,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires line breaks between the declarators of one declaration.
    ///
    /// ### Why is this bad?
    ///
    /// Initializers on one line are easy to read as one expression.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// var a, b, c = 0;
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// var a, b,
    ///   c = 0;
    /// ```
    /// <!-- oxfmt-ignore-end -->
    OneVarDeclarationPerLine,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Mode,
    version = "1.100.0",
    short_description = "Require or disallow newlines around variable declarations.",
);

impl Rule for OneVarDeclarationPerLine {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Mode>>(value).map(|mode| Self(mode.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::VariableDeclaration(declaration) = node.kind() else { return };
        if matches!(
            ctx.nodes().parent_kind(node.id()),
            AstKind::ForStatement(_) | AstKind::ForInStatement(_) | AstKind::ForOfStatement(_)
        ) {
            return;
        }
        let source_code = ctx.source_code();
        for pair in declaration.declarations.windows(2) {
            let (previous, current) = (&pair[0], &pair[1]);
            if source_code.is_same_line(previous.span.end, current.span.start)
                && (self.0 == Mode::Always || previous.init.is_some() || current.init.is_some())
            {
                ctx.diagnostic_with_fix(
                    OxcDiagnostic::warn("Expected variable declaration to be on a new line.")
                        .with_label(current.span),
                    |fixer| fixer.insert_text_before_range(current.span, "\n"),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<OneVarDeclarationPerLine>();
}
