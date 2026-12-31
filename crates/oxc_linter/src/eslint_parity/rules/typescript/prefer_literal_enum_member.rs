use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{Expression, TSEnumDeclaration, TSEnumMemberName},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_syntax::operator::{BinaryOperator, UnaryOperator};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{ast_utils::static_string_value, js_text::js_text},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct PreferLiteralEnumMember(Config);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
struct Config {
    /// Whether to allow bitwise expressions, also with other members of the enum.
    allow_bitwise_expressions: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires enum values to be literals.
    ///
    /// ### Why is this bad?
    ///
    /// An expression in an enum can read variables, and its value is then not plain to see.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// enum Invalid {
    ///   A = 2 + 2,
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// enum Valid {
    ///   A = 'a',
    /// }
    /// ```
    PreferLiteralEnumMember,
    typescript,
    restriction,
    config = Config,
    version = "1.100.0",
    short_description = "Require all enum members to be literal values.",
);

impl Rule for PreferLiteralEnumMember {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::TSEnumMember(member) = node.kind() else { return };
        let Some(initializer) = &member.initializer else { return };
        let body = ctx.nodes().parent_id(node.id());
        let AstKind::TSEnumDeclaration(declaration) = ctx.nodes().parent_kind(body) else { return };
        if self.is_allowed(initializer, false, declaration) {
            return;
        }
        let message = if self.0.allow_bitwise_expressions {
            "Explicit enum value must only be a literal value (string or number) or a bitwise expression."
        } else {
            "Explicit enum value must only be a literal value (string or number)."
        };
        // ESTree has the name without the brackets of `['a']`
        let name = match &member.id {
            TSEnumMemberName::Identifier(id) => id.span,
            TSEnumMemberName::String(literal) | TSEnumMemberName::ComputedString(literal) => {
                literal.span
            }
            TSEnumMemberName::ComputedTemplateString(template) => template.span,
        };
        ctx.diagnostic(OxcDiagnostic::warn(message).with_label(name));
    }
}

impl PreferLiteralEnumMember {
    /// @param `in_bitwise` - Whether a bitwise operator is around, where members of the enum count.
    fn is_allowed(
        &self,
        value: &Expression,
        in_bitwise: bool,
        declaration: &TSEnumDeclaration,
    ) -> bool {
        let value = value.without_parentheses();
        if in_bitwise && is_own_member(value, declaration) {
            return true;
        }
        let allow_bitwise = self.0.allow_bitwise_expressions;
        match value {
            Expression::BooleanLiteral(_)
            | Expression::NullLiteral(_)
            | Expression::NumericLiteral(_)
            | Expression::BigIntLiteral(_)
            | Expression::RegExpLiteral(_)
            | Expression::StringLiteral(_) => true,
            Expression::TemplateLiteral(template) => template.expressions.is_empty(),
            Expression::UnaryExpression(unary) => match unary.operator {
                UnaryOperator::UnaryNegation | UnaryOperator::UnaryPlus => {
                    self.is_allowed(&unary.argument, in_bitwise, declaration)
                }
                UnaryOperator::BitwiseNot => {
                    allow_bitwise && self.is_allowed(&unary.argument, true, declaration)
                }
                _ => false,
            },
            Expression::BinaryExpression(binary) => {
                allow_bitwise
                    && matches!(
                        binary.operator,
                        BinaryOperator::BitwiseAnd
                            | BinaryOperator::BitwiseXOR
                            | BinaryOperator::ShiftLeft
                            | BinaryOperator::ShiftRight
                            | BinaryOperator::ShiftRightZeroFill
                            | BinaryOperator::BitwiseOR
                    )
                    && self.is_allowed(&binary.left, true, declaration)
                    && self.is_allowed(&binary.right, true, declaration)
            }
            _ => false,
        }
    }
}

fn has_member(declaration: &TSEnumDeclaration, name: &str) -> bool {
    declaration.body.members.iter().any(|member| match &member.id {
        TSEnumMemberName::Identifier(id) => id.name == name,
        TSEnumMemberName::String(literal) | TSEnumMemberName::ComputedString(literal) => {
            js_text(literal.value) == name
        }
        TSEnumMemberName::ComputedTemplateString(_) => false,
    })
}

/// Whether the value names a member of its own enum.
fn is_own_member(value: &Expression, declaration: &TSEnumDeclaration) -> bool {
    let is_enum = |object: &Expression| matches!(object.without_parentheses(), Expression::Identifier(id) if id.name == declaration.id.name);
    match value {
        Expression::Identifier(id) => has_member(declaration, id.name.as_str()),
        Expression::StaticMemberExpression(member) if is_enum(&member.object) => {
            has_member(declaration, member.property.name.as_str())
        }
        Expression::ComputedMemberExpression(member) if is_enum(&member.object) => {
            match member.expression.without_parentheses() {
                // The original reads `A[B]` as `A.B`
                Expression::Identifier(id) => has_member(declaration, id.name.as_str()),
                property => static_string_value(property)
                    .is_some_and(|name| !name.is_empty() && has_member(declaration, &name)),
            }
        }
        _ => false,
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferLiteralEnumMember>();
}
