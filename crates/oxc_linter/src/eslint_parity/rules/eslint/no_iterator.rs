use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{ast_utils::member_node_name, estree_nodes::member_expression},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoIterator;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows the `__iterator__` property.
    ///
    /// ### Why is this bad?
    ///
    /// Only old versions of Firefox knew `__iterator__`. `Symbol.iterator` replaces it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// Foo.prototype.__iterator__ = function() {};
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// Foo.prototype[Symbol.iterator] = function() {};
    /// ```
    NoIterator,
    eslint,
    correctness,
    version = "1.100.0",
    short_description = "Disallow the use of the `__iterator__` property.",
);

impl Rule for NoIterator {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if !matches!(
            node.kind(),
            AstKind::StaticMemberExpression(_)
                | AstKind::ComputedMemberExpression(_)
                | AstKind::TSQualifiedName(_)
        ) {
            return;
        }
        if member_node_name(node).as_deref() != Some("__iterator__") {
            return;
        }
        // A qualified name is a member only in `implements` and in the `extends` of an interface
        let Some(member) = member_expression(node, ctx) else { return };
        ctx.diagnostic(
            OxcDiagnostic::warn("Reserved name '__iterator__'.").with_label(member.span),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoIterator>();
}
