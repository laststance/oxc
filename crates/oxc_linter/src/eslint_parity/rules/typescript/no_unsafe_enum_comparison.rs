use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;
use oxc_type_aware::{checker::Type, core::P};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        static_value::static_value_without_names,
        typescript::unparenthesized,
        typescript_enums::{enum_key_for_literal, enum_literals, is_mismatched_enum_comparison},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUnsafeEnumComparison;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows comparing a member of an enum with a plain number or text.
    ///
    /// ### Why is this bad?
    ///
    /// Someone can change the value of the member, and the comparison then never fits.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// enum Fruit {
    ///   Apple,
    /// }
    /// declare let fruit: Fruit;
    /// fruit === 0;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// enum Fruit {
    ///   Apple,
    /// }
    /// declare let fruit: Fruit;
    /// fruit === Fruit.Apple;
    /// ```
    NoUnsafeEnumComparison,
    typescript,
    suspicious,
    suggestion,
    types,
    version = "1.100.0",
    short_description = "Disallow comparing an enum value with a non-enum value.",
);

impl Rule for NoUnsafeEnumComparison {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::BinaryExpression(comparison)
                if comparison.operator.is_equality() || comparison.operator.is_compare() =>
            {
                let types = ctx.types();
                let (left, right) =
                    (types.type_of(&comparison.left), types.type_of(&comparison.right));
                if !is_mismatched_enum_comparison(&mut types.checker(), left, right) {
                    return;
                }
                let message = "The two values in this comparison do not have a shared enum type.";
                let diagnostic = OxcDiagnostic::warn(message).with_label(comparison.span);
                let change = member_for(left, &comparison.right, ctx)
                    .or_else(|| member_for(right, &comparison.left, ctx));
                match change {
                    Some((span, code)) => ctx.diagnostic_with_suggestion(diagnostic, |fixer| {
                        fixer
                            .replace(span, code)
                            .with_message("Replace with an enum value comparison.")
                    }),
                    None => ctx.diagnostic(diagnostic),
                }
            }
            AstKind::SwitchStatement(statement) => {
                let types = ctx.types();
                let left = types.type_of(&statement.discriminant);
                for case in &statement.cases {
                    let Some(test) = &case.test else { continue };
                    let right = types.type_of(test);
                    if is_mismatched_enum_comparison(&mut types.checker(), left, right) {
                        let message = "The case statement does not have a shared enum type with the switch predicate.";
                        ctx.diagnostic(OxcDiagnostic::warn(message).with_label(case.span));
                    }
                }
            }
            _ => {}
        }
    }
}

/// The member of the enum that the plain value stands for, and the place of that value.
fn member_for<'a>(
    enum_type: P<Type>,
    value: &'a Expression<'a>,
    ctx: &LintContext<'a>,
) -> Option<(oxc_span::Span, String)> {
    let literals = enum_literals(enum_type);
    if literals.is_empty() {
        return None;
    }
    let value = unparenthesized(value);
    let code = enum_key_for_literal(&literals, &static_value_without_names(value, ctx)?)?;
    Some((value.span(), code))
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnsafeEnumComparison>();
}
