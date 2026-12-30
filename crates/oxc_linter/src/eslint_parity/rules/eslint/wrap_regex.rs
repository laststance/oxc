use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::eslint_blocks::is_parenthesised,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct WrapRegex;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires parentheses around a regex literal whose property is read.
    ///
    /// ### Why is this bad?
    ///
    /// The `/` of a regex reads like a division there.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// /foo/.test(bar);
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// (/foo/).test(bar);
    /// ```
    /// <!-- oxfmt-ignore-end -->
    WrapRegex,
    eslint,
    style,
    tokens,
    fix = fix,
    version = "1.100.0",
    short_description = "Require parenthesis around regex literals.",
);

impl Rule for WrapRegex {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::RegExpLiteral(literal) = node.kind() else { return };
        let parent = ctx
            .nodes()
            .ancestor_kinds(node.id())
            .find(|kind| !matches!(kind, AstKind::ParenthesizedExpression(_)));
        let object = match parent {
            Some(AstKind::StaticMemberExpression(member)) => &member.object,
            Some(AstKind::ComputedMemberExpression(member)) => &member.object,
            Some(AstKind::PrivateFieldExpression(member)) => &member.object,
            _ => return,
        };
        // The regex can also be the property in brackets
        if object.without_parentheses().span() != literal.span {
            return;
        }
        let source_code = ctx.source_code();
        if !is_parenthesised(&source_code, literal.span) {
            let text = format!("({})", source_code.text_of(literal.span));
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn("Wrap the regexp literal in parens to disambiguate the slash.")
                    .with_label(literal.span),
                |fixer| fixer.replace(literal.span, text),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<WrapRegex>();
}
