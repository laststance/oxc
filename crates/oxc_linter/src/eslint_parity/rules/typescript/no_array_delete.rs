use oxc_ast::{
    AstKind,
    ast::{Expression, UnaryOperator},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};
use oxc_type_aware::{
    checker::{Checker, Type},
    core::P,
};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::typescript::{constrained_type_of, unparenthesized},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoArrayDelete;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `delete` on the elements of an array.
    ///
    /// ### Why is this bad?
    ///
    /// The array keeps its length and has a hole instead of the element.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// const names = ['Ada', 'Grace'];
    /// delete names[0];
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// const names = ['Ada', 'Grace'];
    /// names.splice(0, 1);
    /// ```
    NoArrayDelete,
    typescript,
    correctness,
    suggestion,
    tokens,
    types,
    version = "1.100.0",
    short_description = "Disallow using the `delete` operator on array values.",
);

impl Rule for NoArrayDelete {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::UnaryExpression(unary) = node.kind() else { return };
        if unary.operator != UnaryOperator::Delete {
            return;
        }
        let (object, key, is_sequence) = match unparenthesized(&unary.argument) {
            Expression::StaticMemberExpression(it) => (&it.object, it.property.span, false),
            Expression::PrivateFieldExpression(it) => (&it.object, it.field.span, false),
            Expression::ComputedMemberExpression(it) => {
                let key = unparenthesized(&it.expression);
                (&it.object, key.span(), matches!(key, Expression::SequenceExpression(_)))
            }
            _ => return,
        };
        let types = ctx.types();
        let ty = constrained_type_of(types, object);
        if !is_array(&types.checker(), ty) {
            return;
        }
        let message = "Using the `delete` operator with an array expression is unsafe.";
        let diagnostic = OxcDiagnostic::warn(message).with_label(unary.span);
        ctx.diagnostic_with_suggestion(diagnostic, |fixer| {
            let object = ctx.source_range(unparenthesized(object).span());
            let key = ctx.source_range(key);
            let code = if is_sequence {
                format!("{object}.splice(({key}), 1)")
            } else {
                format!("{object}.splice({key}, 1)")
            };
            fixer
                .replace(unary.span, with_comments(unary.span, &code, ctx))
                .with_message("Use `array.splice()` instead.")
        });
    }
}

fn is_array(checker: &Checker, ty: P<Type>) -> bool {
    let is_array = |ty: P<Type>| checker.is_array_type(ty) || ty.is_tuple_type();
    if ty.is_union() {
        ty.types().iter().all(|part| is_array(*part))
    } else if ty.is_intersection() {
        ty.types().iter().any(|part| is_array(*part))
    } else {
        is_array(ty)
    }
}

/// Puts the comments of the old code on lines of their own before the new code.
fn with_comments(span: Span, code: &str, ctx: &LintContext<'_>) -> String {
    let source = ctx.source_code();
    let comments = source.comments_in(span);
    if comments.is_empty() {
        return code.to_string();
    }
    let separator = format!("\n{}", " ".repeat(source.column_of(span.start)));
    let mut lines: Vec<&str> =
        comments.iter().map(|comment| source.text_of(comment.span)).collect();
    lines.push(code);
    lines.join(&separator)
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoArrayDelete>();
}
