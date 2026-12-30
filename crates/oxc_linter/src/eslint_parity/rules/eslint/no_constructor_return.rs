use oxc_ast::{AstKind, ast::MethodDefinitionKind};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode, context::LintContext, eslint_parity::utils::estree_nodes::is_function, rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoConstructorReturn;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows returning a value from a constructor.
    ///
    /// ### Why is this bad?
    ///
    /// The value replaces the new instance, which is rarely what `new` should give.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// class A { constructor(a) { this.a = a; return a; } }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// class A { constructor(a) { this.a = a; return; } }
    /// ```
    NoConstructorReturn,
    eslint,
    pedantic,
    version = "1.100.0",
    short_description = "Disallow returning a value from a constructor.",
);

impl Rule for NoConstructorReturn {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::ReturnStatement(statement) = node.kind() else { return };
        if statement.argument.is_none() {
            return;
        }
        // The closest function or static block, which the `return` leaves
        let mut ancestors = ctx.nodes().ancestor_kinds(node.id());
        let is_body =
            |kind: &AstKind| is_function(*kind) || matches!(kind, AstKind::StaticBlock(_));
        if ancestors.any(|kind| is_body(&kind))
            && matches!(
                ancestors.next(),
                Some(AstKind::MethodDefinition(method))
                    if method.kind == MethodDefinitionKind::Constructor
            )
        {
            ctx.diagnostic(
                OxcDiagnostic::warn("Unexpected return statement in constructor.")
                    .with_label(statement.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoConstructorReturn>();
}
