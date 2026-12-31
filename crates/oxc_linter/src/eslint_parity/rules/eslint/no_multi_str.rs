use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{source_code::is_line_break, utils::estree_nodes::parent},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoMultiStr;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows strings that go on over more than one line.
    ///
    /// ### Why is this bad?
    ///
    /// A `\` at the end of a line is easy to miss, and a space after it breaks the code.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// var x = "Line 1 \
    /// Line 2";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// var x = "Line 1\n" +
    ///     "Line 2";
    /// ```
    NoMultiStr,
    eslint,
    style,
    version = "1.100.0",
    short_description = "Disallow multiline strings.",
);

impl Rule for NoMultiStr {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::StringLiteral(literal) = node.kind() else { return };
        if !ctx.source_range(literal.span).contains(is_line_break) {
            return;
        }
        // Strings of JSX can go on over lines
        if matches!(
            parent(node.id(), ctx).kind(),
            AstKind::JSXAttribute(_)
                | AstKind::JSXExpressionContainer(_)
                | AstKind::JSXSpreadAttribute(_)
                | AstKind::JSXSpreadChild(_)
        ) {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn("Multiline support is limited to browsers supporting ES5 only.")
                .with_label(literal.span),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoMultiStr>();
}
