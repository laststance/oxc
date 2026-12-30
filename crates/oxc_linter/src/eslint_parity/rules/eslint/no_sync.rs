use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::estree_nodes::is_function,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct NoSync {
    /// Allow synchronous methods outside of functions.
    allow_at_root_level: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows members whose name ends in `Sync`.
    ///
    /// ### Why is this bad?
    ///
    /// A synchronous call blocks Node.js until it is done. A server cannot answer any other request
    /// in that time.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// fs.existsSync(somePath);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// async(function () {
    ///   // ...
    /// });
    /// ```
    NoSync,
    eslint,
    restriction,
    config = NoSync,
    version = "1.100.0",
    short_description = "Disallow synchronous methods.",
);

impl Rule for NoSync {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let (name, span) = match node.kind() {
            AstKind::StaticMemberExpression(member) => (member.property.name.as_str(), member.span),
            AstKind::PrivateFieldExpression(member) => (member.field.name.as_str(), member.span),
            // The original also reads the name of a variable in brackets
            AstKind::ComputedMemberExpression(member) => {
                match member.expression.without_parentheses() {
                    Expression::Identifier(id) => (id.name.as_str(), member.span),
                    _ => return,
                }
            }
            _ => return,
        };
        if name.ends_with("Sync")
            && (!self.allow_at_root_level || ctx.nodes().ancestor_kinds(node.id()).any(is_function))
        {
            ctx.diagnostic(
                OxcDiagnostic::warn(format!("Unexpected sync method: '{name}'.")).with_label(span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoSync>();
}
