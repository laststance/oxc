use std::borrow::Cow;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::{Kind, Token};
use oxc_span::GetSpan;
use oxc_syntax::operator::BinaryOperator;

use crate::{AstNode, context::LintContext, eslint_parity::SourceCode, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct NoSelfCompare;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a comparison of a value with itself.
    ///
    /// ### Why is this bad?
    ///
    /// It is often a typo. To test for `NaN`, `Number.isNaN` says what is meant.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// if (x === x) {}
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// if (x === y) {}
    /// ```
    NoSelfCompare,
    eslint,
    pedantic,
    tokens,
    version = "1.100.0",
    short_description = "Disallow comparisons where both sides are exactly the same.",
);

/// A name with its `\\uXXXX` and `\\u{X}` escapes read.
fn unescape_identifier(text: &str) -> String {
    let mut name = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("\\u") {
        name.push_str(before);
        let (digits, after) = match after.strip_prefix('{').and_then(|it| it.split_once('}')) {
            Some(braced) => braced,
            None => after.split_at(after.len().min(4)),
        };
        name.extend(u32::from_str_radix(digits, 16).ok().and_then(char::from_u32));
        rest = after;
    }
    name.push_str(rest);
    name
}

/// `token.value`, which `acorn` gives for a name without its escapes.
fn token_value<'c>(
    source_code: &SourceCode<'c>,
    token: &Token,
    is_typescript: bool,
) -> Cow<'c, str> {
    let text = source_code.value(token);
    if !is_typescript && text.contains('\\') && token.kind() == Kind::Ident {
        Cow::Owned(unescape_identifier(text))
    } else {
        Cow::Borrowed(text)
    }
}

impl Rule for NoSelfCompare {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::BinaryExpression(binary) = node.kind() else { return };
        if !matches!(
            binary.operator,
            BinaryOperator::StrictEquality
                | BinaryOperator::Equality
                | BinaryOperator::StrictInequality
                | BinaryOperator::Inequality
                | BinaryOperator::GreaterThan
                | BinaryOperator::LessThan
                | BinaryOperator::GreaterEqualThan
                | BinaryOperator::LessEqualThan
        ) {
            return;
        }
        let source_code = ctx.source_code();
        let left = source_code.tokens_in(binary.left.without_parentheses().span());
        let right = source_code.tokens_in(binary.right.without_parentheses().span());
        let is_typescript = ctx.source_type().is_typescript();
        if left.len() == right.len()
            && left.iter().zip(right).all(|(left, right)| {
                left.kind() == right.kind()
                    && token_value(&source_code, left, is_typescript)
                        == token_value(&source_code, right, is_typescript)
            })
        {
            ctx.diagnostic(
                OxcDiagnostic::warn("Comparing to itself is potentially pointless.")
                    .with_label(binary.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoSelfCompare>();
}
