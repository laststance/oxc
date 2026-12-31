use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::estree_nodes::parent,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct NoPlusplus {
    /// Allow `++` and `--` in the last part of a `for` statement.
    allow_for_loop_afterthoughts: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `++` and `--`.
    ///
    /// ### Why is this bad?
    ///
    /// A missing semicolon can join them with the wrong line.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// foo++;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// foo += 1;
    /// ```
    NoPlusplus,
    eslint,
    restriction,
    config = NoPlusplus,
    version = "1.100.0",
    short_description = "Disallow the unary operators `++` and `--`.",
);

/// Whether the expression is, or is part of a sequence that is, the last part of a `for`.
fn is_for_loop_afterthought(node: &AstNode, ctx: &LintContext) -> bool {
    let around = parent(node.id(), ctx);
    match around.kind() {
        AstKind::SequenceExpression(_) => is_for_loop_afterthought(around, ctx),
        AstKind::ForStatement(statement) => statement
            .update
            .as_ref()
            .is_some_and(|update| update.without_parentheses().span() == node.span()),
        _ => false,
    }
}

impl Rule for NoPlusplus {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::UpdateExpression(update) = node.kind() else { return };
        if self.allow_for_loop_afterthoughts && is_for_loop_afterthought(node, ctx) {
            return;
        }
        let message = format!("Unary operator '{}' used.", update.operator.as_str());
        ctx.diagnostic(OxcDiagnostic::warn(message).with_label(update.span));
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoPlusplus>();
}
