use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::GetSpan;
use oxc_syntax::operator::{BinaryOperator, LogicalOperator};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        eslint_b::{
            is_start_of_expression_statement, is_undeclared_variable, needs_preceding_semicolon,
        },
        eslint_blocks::is_parenthesised,
        estree_nodes::parent,
    },
    fixer::{RuleFix, RuleFixer},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoEqNull;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `== null` and `!= null`.
    ///
    /// ### Why is this bad?
    ///
    /// `==` against `null` also matches `undefined`, which the reader may not expect.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// if (foo == null) { bar(); }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// if (foo === null) { bar(); }
    /// ```
    NoEqNull,
    eslint,
    restriction,
    tokens,
    suggestion,
    version = "1.100.0",
    short_description = "Disallow `null` comparisons without type-checking operators.",
);

/// An expression that can be written twice without running anything twice.
fn is_simple_reference(expression: &Expression) -> bool {
    match expression.without_parentheses() {
        Expression::Identifier(_)
        | Expression::ImportMeta(_)
        | Expression::NewTarget(_)
        | Expression::Super(_)
        | Expression::ThisExpression(_) => true,
        Expression::ChainExpression(chain) => {
            chain.expression.as_member_expression().is_some_and(|member| {
                is_simple_reference(member.object())
                    && match member {
                        oxc_ast::ast::MemberExpression::ComputedMemberExpression(member) => {
                            is_simple_key(&member.expression)
                        }
                        _ => true,
                    }
            })
        }
        Expression::ComputedMemberExpression(member) => {
            is_simple_reference(&member.object) && is_simple_key(&member.expression)
        }
        Expression::StaticMemberExpression(member) => is_simple_reference(&member.object),
        Expression::PrivateFieldExpression(member) => is_simple_reference(&member.object),
        _ => false,
    }
}

/// The key in `a[key]`, where a literal is fine too.
fn is_simple_key(expression: &Expression) -> bool {
    matches!(
        expression.without_parentheses(),
        Expression::BooleanLiteral(_)
            | Expression::NullLiteral(_)
            | Expression::NumericLiteral(_)
            | Expression::BigIntLiteral(_)
            | Expression::RegExpLiteral(_)
            | Expression::StringLiteral(_)
    ) || is_simple_reference(expression)
}

impl Rule for NoEqNull {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::BinaryExpression(binary) = node.kind() else { return };
        let (expected, logical) = match binary.operator {
            BinaryOperator::Equality => ("===", LogicalOperator::Or),
            BinaryOperator::Inequality => ("!==", LogicalOperator::And),
            _ => return,
        };
        let is_null = |expression: &Expression| {
            matches!(expression.without_parentheses(), Expression::NullLiteral(_))
        };
        let null_on_right = is_null(&binary.right);
        if !null_on_right && !is_null(&binary.left) {
            return;
        }
        let diagnostic = OxcDiagnostic::warn(format!("Use '{expected}' to compare with null."))
            .with_label(binary.span);
        let source_code = ctx.source_code();
        let kind = if expected == "===" { Kind::Eq2 } else { Kind::Neq };
        let Some(operator) = source_code.token_after_of(binary.left.span().end, kind) else {
            return ctx.diagnostic(diagnostic);
        };
        let operator = operator.span();
        let replace = |fixer: RuleFixer<'_, 'a>| {
            fixer
                .replace(operator, expected)
                .with_message(format!("Use '{expected}' to compare with null only."))
        };
        let operand = if null_on_right { &binary.left } else { &binary.right };
        let scopes = ctx.scope_manager();
        if !is_simple_reference(operand)
            || !is_undeclared_variable(ctx, scopes, scopes.scope_of(node.id(), ctx), "undefined")
        {
            return ctx.diagnostic_with_suggestion(diagnostic, replace);
        }

        let operand = ctx.source_range(operand.without_parentheses().span());
        let comparison = if null_on_right {
            format!("{operand} {expected} undefined")
        } else {
            format!("undefined {expected} {operand}")
        };
        let needs_parentheses = !is_parenthesised(&source_code, binary.span)
            && match parent(node.id(), ctx).kind() {
                AstKind::BinaryExpression(_) | AstKind::PrivateInExpression(_) => true,
                AstKind::LogicalExpression(around) => around.operator != logical,
                _ => false,
            };
        ctx.diagnostic_with_suggestions(diagnostic, {
            let fixer = RuleFixer::new(FixKind::Suggestion, ctx);
            let first: RuleFix = replace(fixer);
            let multi = fixer.for_multifix();
            let mut both = multi.new_fix_with_capacity(3);
            let mut closing = "";
            if needs_parentheses {
                let semicolon = is_start_of_expression_statement(node, ctx)
                    && needs_preceding_semicolon(ctx, binary.span.start);
                let open = if semicolon { ";(" } else { "(" };
                both.push(multi.insert_text_before_range(binary.span, open));
                closing = ")";
            }
            both.push(multi.replace(operator, expected));
            both.push(multi.insert_text_after_range(
                binary.span,
                format!(" {} {comparison}{closing}", logical.as_str()),
            ));
            let both = both
                .with_message(format!("Use '{expected}' to compare with both null and undefined."));
            [first, both]
        });
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoEqNull>();
}
