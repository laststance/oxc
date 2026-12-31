use oxc_ast::AstKind;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode, context::LintContext,
    eslint_parity::utils::typescript_extends_b::check_useless_constructor, rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUselessConstructor;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports a constructor that does what the class does without it.
    ///
    /// ### Why is this bad?
    ///
    /// JavaScript adds the same constructor by itself.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// class Shape {
    ///   constructor() {}
    /// }
    ///
    /// class Square extends Shape {
    ///   constructor(...args) {
    ///     super(...args);
    ///   }
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// class Shape {}
    ///
    /// class Square extends Shape {
    ///   constructor(size) {
    ///     super();
    ///     this.size = size;
    ///   }
    /// }
    /// ```
    NoUselessConstructor,
    eslint,
    suspicious,
    tokens,
    suggestion,
    version = "1.100.0",
    short_description = "Disallow unnecessary constructors.",
);

impl Rule for NoUselessConstructor {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::MethodDefinition(method) = node.kind() else { return };
        let class = ctx.nodes().parent_id(ctx.nodes().parent_id(node.id()));
        if let AstKind::Class(class) = ctx.nodes().kind(class) {
            check_useless_constructor(method, class, ctx);
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUselessConstructor>();
}
