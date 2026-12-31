use oxc_ast::AstKind;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{
        rules::import::dynamic_import_chunkname::{ChunknameRule, Config},
        utils::import::Original,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct DynamicImportChunkname(Box<ChunknameRule>);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a comment with a `webpackChunkName` in front of the path of each dynamic import.
    ///
    /// ### Why is this bad?
    ///
    /// Without the comment, webpack names the chunk with a number. The number can change with each
    /// build, so browsers cannot cache the file for long.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import("someModule");
    /// import(/* someModule */ "someModule");
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import(/* webpackChunkName: "someModule" */ "someModule");
    /// ```
    DynamicImportChunkname,
    import_x,
    style,
    tokens,
    suggestion,
    config = Config,
    version = "1.100.0",
    short_description = "Require a `webpackChunkName` comment in dynamic imports.",
);

impl Rule for DynamicImportChunkname {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        ChunknameRule::new(value, Original::ImportX).map(|rule| Self(Box::new(rule)))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if !matches!(node.kind(), AstKind::ImportExpression(_) | AstKind::CallExpression(_)) {
            return;
        }
        self.0.run(node, ctx, Original::ImportX);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<DynamicImportChunkname>();
}
