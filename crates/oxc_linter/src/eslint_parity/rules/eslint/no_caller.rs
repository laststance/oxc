use oxc_ast::{AstKind, ast::TSTypeName};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{eslint_blocks::is_heritage_member, estree_nodes::identifier_name},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoCaller;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `arguments.caller` and `arguments.callee`.
    ///
    /// ### Why is this bad?
    ///
    /// Both stop engines from optimizing the function, and strict mode throws on them.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// function factorial(n) { return n * arguments.callee(n - 1); }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// function factorial(n) { return n * factorial(n - 1); }
    /// ```
    NoCaller,
    eslint,
    correctness,
    version = "1.100.0",
    short_description = "Disallow `arguments.caller` and `arguments.callee`.",
);

impl Rule for NoCaller {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        // A computed member never counts, so only these three kinds matter
        let (object, property, span) = match node.kind() {
            AstKind::StaticMemberExpression(member) => {
                (identifier_name(&member.object), member.property.name.as_str(), member.span)
            }
            AstKind::PrivateFieldExpression(member) => {
                (identifier_name(&member.object), member.field.name.as_str(), member.span)
            }
            // `implements arguments.callee` is a member expression to typescript-estree
            AstKind::TSQualifiedName(name) if is_heritage_member(node, ctx) => {
                let TSTypeName::IdentifierReference(object) = &name.left else { return };
                (Some(object.name.as_str()), name.right.name.as_str(), name.span)
            }
            _ => return,
        };
        if object == Some("arguments") && matches!(property, "caller" | "callee") {
            ctx.diagnostic(
                OxcDiagnostic::warn(format!("Avoid arguments.{property}.")).with_label(span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoCaller>();
}
