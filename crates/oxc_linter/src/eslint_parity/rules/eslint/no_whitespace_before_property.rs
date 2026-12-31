use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::Span;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        eslint_tokens::is_decimal_integer,
        estree_nodes::{Member, member_expression},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoWhitespaceBeforeProperty;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows whitespace before a property.
    ///
    /// ### Why is this bad?
    ///
    /// `foo . bar` reads like two things. It is usually a typo.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// foo. bar();
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// foo.bar();
    /// ```
    NoWhitespaceBeforeProperty,
    eslint,
    style,
    tokens,
    fix = fix,
    version = "1.100.0",
    short_description = "Disallow whitespace before properties.",
);

impl Rule for NoWhitespaceBeforeProperty {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if !matches!(
            node.kind(),
            AstKind::StaticMemberExpression(_)
                | AstKind::ComputedMemberExpression(_)
                | AstKind::PrivateFieldExpression(_)
                | AstKind::TSQualifiedName(_)
        ) {
            return;
        }
        let Some(Member { span, object, object_expression, property, computed, optional }) =
            member_expression(node, ctx)
        else {
            return;
        };
        let source_code = ctx.source_code();
        if !source_code.is_same_line(object.end, property.start) {
            return;
        }
        let (left, right) = if computed {
            let Some(bracket) = source_code.token_before_of(property.start, Kind::LBrack) else {
                return;
            };
            let mut left = source_code.token_before(bracket.start());
            // Skips the `?.` of `a?.[b]`
            if optional {
                left = left.and_then(|token| source_code.token_before(token.start()));
            }
            (left, bracket)
        } else {
            let Some(name) = source_code.first_token(property) else { return };
            // Skips the dot
            let left = source_code
                .token_before(name.start())
                .and_then(|dot| source_code.token_before(dot.start()));
            (left, name)
        };
        let Some(left) = left else { return };
        if !source_code.is_space_between(left.end(), right.start()) {
            return;
        }
        let diagnostic = OxcDiagnostic::warn(format!(
            "Unexpected whitespace before property {}.",
            source_code.text_of(property)
        ))
        .with_label(span);

        // `5.toString()` would be a syntax error, and a comment must stay
        let is_integer = !computed
            && !optional
            && matches!(object_expression, Some(Expression::NumericLiteral(literal))
                if is_decimal_integer(source_code.text_of(literal.span)));
        if is_integer || source_code.comments_exist_between(left.end(), right.start()) {
            ctx.diagnostic(diagnostic);
            return;
        }
        let text = if optional {
            "?."
        } else if computed {
            ""
        } else {
            "."
        };
        ctx.diagnostic_with_fix(diagnostic, |fixer| {
            fixer.replace(Span::new(left.end(), right.start()), text)
        });
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoWhitespaceBeforeProperty>();
}
