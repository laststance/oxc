use std::borrow::Cow;

use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_ecmascript::StringToNumber;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;
use oxc_syntax::{number::ToJsString, operator::UnaryOperator};

use crate::{AstNode, context::LintContext, eslint_parity::utils::js_text::js_text, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct NoDuplicateEnumValues;

/// Value of an enum member that the original can tell.
enum Value<'a> {
    String(Cow<'a, str>),
    Number(f64),
}

impl Value<'_> {
    /// `Object.is`, which keeps `0` and `-0` apart.
    fn is(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::String(a), Self::String(b)) => a == b,
            (Self::Number(a), Self::Number(b)) => a.to_bits() == b.to_bits(),
            _ => false,
        }
    }
}

/// Value of an enum member that the original compares.
fn member_value<'a>(initializer: &Expression<'a>) -> Option<Value<'a>> {
    Some(match initializer.without_parentheses() {
        Expression::StringLiteral(literal) => Value::String(js_text(literal.value)),
        Expression::NumericLiteral(literal) => Value::Number(literal.value),
        Expression::UnaryExpression(unary)
            if matches!(
                unary.operator,
                UnaryOperator::UnaryNegation | UnaryOperator::UnaryPlus
            ) =>
        {
            let number = match member_value(&unary.argument)? {
                Value::Number(number) => number,
                Value::String(string) => string.as_ref().string_to_number(),
            };
            if number.is_nan() {
                return None;
            }
            Value::Number(if unary.operator == UnaryOperator::UnaryNegation {
                -number
            } else {
                number
            })
        }
        Expression::TemplateLiteral(template) => Value::String(js_text(template.single_quasi()?)),
        _ => return None,
    })
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows two enum members with the same value.
    ///
    /// ### Why is this bad?
    ///
    /// The reverse lookup of the enum then finds only one of them.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// enum E {
    ///   A = 0,
    ///   B = 0,
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// enum E {
    ///   A = 0,
    ///   B = 1,
    /// }
    /// ```
    NoDuplicateEnumValues,
    typescript,
    pedantic,
    version = "1.100.0",
    short_description = "Disallow duplicate enum member values.",
);

impl Rule for NoDuplicateEnumValues {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::TSEnumDeclaration(declaration) = node.kind() else { return };
        let mut seen: Vec<Value> = Vec::new();
        for member in &declaration.body.members {
            let Some(value) = member.initializer.as_ref().and_then(member_value) else { continue };
            if !seen.iter().any(|other| other.is(&value)) {
                seen.push(value);
                continue;
            }
            let text = match value {
                Value::String(string) => string,
                Value::Number(0.0) => Cow::Borrowed("0"),
                Value::Number(number) => Cow::Owned(number.to_js_string()),
            };
            ctx.diagnostic(
                OxcDiagnostic::warn(format!("Duplicate enum member value {text}."))
                    .with_label(member.span()),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoDuplicateEnumValues>();
}
