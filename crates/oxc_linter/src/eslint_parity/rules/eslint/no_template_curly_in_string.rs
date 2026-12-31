use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode, context::LintContext, eslint_parity::utils::js_text::literal_value, rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoTemplateCurlyInString;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports `${name}` in a string with normal quotes.
    ///
    /// ### Why is this bad?
    ///
    /// Only a template literal replaces `${name}` with a value. In a normal string the text stays
    /// as it is, which is mostly not what the author wanted.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const greeting = "Hello ${name}!";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const greeting = `Hello ${name}!`;
    /// ```
    NoTemplateCurlyInString,
    eslint,
    style,
    version = "1.100.0",
    short_description = "Disallow template literal placeholder syntax in regular strings.",
);

/// Matches `/\$\{[^}]+\}/u`.
fn has_placeholder(text: &str) -> bool {
    let mut rest = text;
    while let Some(at) = rest.find("${") {
        rest = &rest[at + 2..];
        match rest.find('}') {
            // `${}` is empty, a later one can still match
            Some(0) => {}
            Some(_) => return true,
            None => return false,
        }
    }
    false
}

impl Rule for NoTemplateCurlyInString {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::StringLiteral(literal) = node.kind() else { return };
        if has_placeholder(&literal_value(literal, ctx.semantic())) {
            ctx.diagnostic(
                OxcDiagnostic::warn("Unexpected template string expression.")
                    .with_label(literal.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoTemplateCurlyInString>();
}
