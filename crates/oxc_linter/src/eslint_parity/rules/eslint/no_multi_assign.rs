use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::PropertyDefinitionType};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::estree_nodes::{is_expression, parent},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct NoMultiAssign {
    /// Allow chains that declare nothing, such as `a = b = c`.
    ignore_non_declaration: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows chained assignments.
    ///
    /// ### Why is this bad?
    ///
    /// In `var a = b = 0`, only `a` is declared, and `b` becomes a global.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// var a = b = c = 5;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// var a = 5;
    /// var b = 5;
    /// ```
    NoMultiAssign,
    eslint,
    style,
    config = NoMultiAssign,
    version = "1.100.0",
    short_description = "Disallow use of chained assignment expressions.",
);

impl Rule for NoMultiAssign {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::AssignmentExpression(assignment) = node.kind() else { return };
        let id = node.id();
        let is_chained = match parent(id, ctx).kind() {
            AstKind::VariableDeclarator(declarator) => {
                declarator.init.as_ref().is_some_and(|init| is_expression(init, id))
            }
            // An `abstract` field is another node type in ESTree
            AstKind::PropertyDefinition(property) => {
                property.r#type == PropertyDefinitionType::PropertyDefinition
                    && property.value.as_ref().is_some_and(|value| is_expression(value, id))
            }
            AstKind::AssignmentExpression(outer) => {
                !self.ignore_non_declaration && is_expression(&outer.right, id)
            }
            _ => false,
        };
        if is_chained {
            ctx.diagnostic(
                OxcDiagnostic::warn("Unexpected chained assignment.").with_label(assignment.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoMultiAssign>();
}
