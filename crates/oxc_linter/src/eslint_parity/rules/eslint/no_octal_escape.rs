use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct NoOctalEscape;

/// Finds the first octal escape in the source text of a string.
///
/// @returns The digits after the backslash.
fn octal_escape(raw: &str) -> Option<&str> {
    let bytes = raw.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] != b'\\' {
            at += 1;
            continue;
        }
        let digits = &bytes[at + 1..];
        let is_octal = |index: usize| digits.get(index).is_some_and(|b| matches!(b, b'0'..=b'7'));
        let length = match digits.first() {
            Some(b'0'..=b'3') if is_octal(1) => 2 + usize::from(is_octal(2)),
            Some(b'4'..=b'7') if is_octal(1) => 2,
            // `\0` alone is the NULL character, and no octal escape
            Some(b'0') if matches!(digits.get(1), Some(b'8' | b'9')) => 1,
            Some(b'1'..=b'7') => 1,
            // Skip the escaped character, it can be a backslash
            _ => {
                at += 2;
                continue;
            }
        };
        return Some(&raw[at + 1..at + 1 + length]);
    }
    None
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows octal escape sequences in string literals.
    ///
    /// ### Why is this bad?
    ///
    /// An escape such as `\251` is deprecated since ES5. Strict mode code cannot use it, and a
    /// digit that follows can change its value.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// var foo = "Copyright \251";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// var foo = "Copyright \u00A9";
    /// ```
    NoOctalEscape,
    eslint,
    restriction,
    version = "1.100.0",
    short_description = "Disallow octal escape sequences in string literals.",
);

impl Rule for NoOctalEscape {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::StringLiteral(literal) = node.kind() else { return };
        if let Some(sequence) = octal_escape(ctx.source_range(literal.span)) {
            ctx.diagnostic(
                OxcDiagnostic::warn(format!(
                    "Don't use octal: '\\{sequence}'. Use '\\u....' instead."
                ))
                .with_label(literal.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoOctalEscape>();
}
