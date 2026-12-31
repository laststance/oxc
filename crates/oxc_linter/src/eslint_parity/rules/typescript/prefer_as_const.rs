use oxc_ast::{
    AstKind,
    ast::{Expression, PropertyDefinitionType, TSLiteral, TSType},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct PreferAsConst;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Prefers `as const` over writing the same literal again as a type.
    ///
    /// ### Why is this bad?
    ///
    /// The value is then written twice, and both have to change together.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// let foo: 'bar' = 'bar';
    /// let baz = 'qux' as 'qux';
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// let foo = 'bar' as const;
    /// let baz = 'qux' as const;
    /// ```
    PreferAsConst,
    typescript,
    correctness,
    fix_suggestion,
    version = "1.100.0",
    short_description = "Enforce the use of `as const` over literal type.",
);

impl Rule for PreferAsConst {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::TSAsExpression(cast) => {
                check_assertion(ctx, &cast.expression, &cast.type_annotation);
            }
            AstKind::TSTypeAssertion(cast) => {
                check_assertion(ctx, &cast.expression, &cast.type_annotation);
            }
            AstKind::VariableDeclarator(declarator) => {
                if let (Some(value), Some(annotation)) =
                    (&declarator.init, &declarator.type_annotation)
                {
                    check_annotation(ctx, value, &annotation.type_annotation, annotation.span);
                }
            }
            AstKind::PropertyDefinition(property) => {
                if property.r#type == PropertyDefinitionType::PropertyDefinition
                    && let (Some(value), Some(annotation)) =
                        (&property.value, &property.type_annotation)
                {
                    check_annotation(ctx, value, &annotation.type_annotation, annotation.span);
                }
            }
            _ => {}
        }
    }
}

/// Span of the literal type that is written like the value, if there is one.
fn same_literal(ctx: &LintContext, value: &Expression, annotation: &TSType) -> Option<Span> {
    let value = value.without_parentheses();
    if !matches!(
        value,
        Expression::StringLiteral(_)
            | Expression::NumericLiteral(_)
            | Expression::BigIntLiteral(_)
            | Expression::BooleanLiteral(_)
    ) {
        return None;
    }
    let TSType::TSLiteralType(literal) = annotation.without_parenthesized() else { return None };
    // A template or `-1` is not a `Literal` in ESTree
    if matches!(literal.literal, TSLiteral::TemplateLiteral(_) | TSLiteral::UnaryExpression(_)) {
        return None;
    }
    let span = literal.literal.span();
    (ctx.source_range(value.span()) == ctx.source_range(span)).then_some(span)
}

/// Fixes `value as 'value'`.
fn check_assertion(ctx: &LintContext, value: &Expression, annotation: &TSType) {
    if let Some(span) = same_literal(ctx, value, annotation) {
        ctx.diagnostic_with_fix(
            OxcDiagnostic::warn("Expected a `const` instead of a literal type assertion.")
                .with_label(span),
            |fixer| fixer.replace(span, "const"),
        );
    }
}

/// Suggests `as const` for `const name: 'value' = 'value'`.
///
/// @param `colon_to_end` - The whole annotation, which the suggestion removes.
fn check_annotation(
    ctx: &LintContext,
    value: &Expression,
    annotation: &TSType,
    colon_to_end: Span,
) {
    if let Some(span) = same_literal(ctx, value, annotation) {
        let value = value.without_parentheses().span();
        ctx.diagnostic_with_suggestion(
            OxcDiagnostic::warn(
                "Expected a `const` assertion instead of a literal type annotation.",
            )
            .with_label(span),
            |fixer| {
                let mut fix = fixer.new_fix_with_capacity(2);
                fix.push(fixer.delete_range(colon_to_end));
                fix.push(fixer.insert_text_after(&value, " as const"));
                fix.with_message("You should use `as const` instead of type annotation.")
            },
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferAsConst>();
}
