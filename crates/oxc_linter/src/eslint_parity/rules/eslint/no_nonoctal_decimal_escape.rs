use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{AstNode, context::LintContext, fixer::RuleFixer, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct NoNonoctalDecimalEscape;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows the escapes `\8` and `\9` in strings.
    ///
    /// ### Why is this bad?
    ///
    /// They mean the same as `8` and `9`. The standard only keeps them for old code, and strict
    /// mode refuses them.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const text = "\8";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const text = "8";
    /// ```
    NoNonoctalDecimalEscape,
    eslint,
    correctness,
    suggestion,
    version = "1.100.0",
    short_description = "Disallow `\\8` and `\\9` escape sequences in string literals.",
);

/// Reports one escape.
///
/// @param `escape` - Range of `\8`.
/// @param `follows_null` - Whether `\0` stands right before it.
fn report(escape: Span, follows_null: bool, ctx: &LintContext) {
    let fixer = RuleFixer::new(FixKind::Suggestion, ctx);
    let text = ctx.source_range(escape);
    let digit = &text[1..];
    let suggest = |span: Span, replacement: String, effect: &str| {
        let message = format!("Replace '{}' with '{replacement}'{effect}", ctx.source_range(span));
        fixer.replace(span, replacement).with_message(message)
    };
    let keep = ". This maintains the current functionality.";
    let mut suggestions = if follows_null {
        // `\08` would be an octal escape
        vec![
            suggest(escape.expand_left(2), format!("\\u0000{digit}"), keep),
            suggest(escape, format!("\\u003{digit}"), keep),
        ]
    } else {
        vec![suggest(escape, digit.to_string(), keep)]
    };
    let doubled = format!("\\{text}");
    suggestions.push(suggest(escape, doubled, " to include the actual backslash character."));
    ctx.diagnostic_with_suggestions(
        OxcDiagnostic::warn(format!("Don't use '{text}' escape sequence.")).with_label(escape),
        suggestions,
    );
}

impl Rule for NoNonoctalDecimalEscape {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::StringLiteral(literal) = node.kind() else { return };
        let mut offsets = (literal.span.start..).zip(ctx.source_range(literal.span).bytes());
        // Start of a `\0` that the next character follows
        let mut null_end = None;
        while let Some((start, byte)) = offsets.next() {
            // A backslash and what it escapes belong together
            if byte == b'\\'
                && let Some((_, escaped)) = offsets.next()
            {
                match escaped {
                    b'8' | b'9' => report(Span::sized(start, 2), null_end == Some(start), ctx),
                    b'0' => null_end = Some(start + 2),
                    _ => {}
                }
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoNonoctalDecimalEscape>();
}
