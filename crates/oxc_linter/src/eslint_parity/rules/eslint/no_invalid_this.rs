use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::typescript_extends::is_valid_this,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct NoInvalidThis {
    /// Take a function whose name starts with a capital letter for a constructor.
    cap_is_constructor: bool,
}

impl Default for NoInvalidThis {
    fn default() -> Self {
        Self { cap_is_constructor: true }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `this` where it is `undefined`.
    ///
    /// ### Why is this bad?
    ///
    /// In strict mode, `this` is `undefined` in a function that is no method and no constructor.
    /// Reading a property of it throws a `TypeError`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// "use strict";
    ///
    /// function foo() {
    ///   this.a = 0;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// "use strict";
    ///
    /// function Foo() {
    ///   this.a = 0;
    /// }
    ///
    /// class Bar {
    ///   constructor() {
    ///     this.a = 0;
    ///   }
    /// }
    /// ```
    NoInvalidThis,
    eslint,
    restriction,
    config = NoInvalidThis,
    version = "1.100.0",
    short_description =
        "Disallow use of `this` in contexts where the value of `this` is `undefined`.",
);

impl Rule for NoInvalidThis {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::ThisExpression(this) = node.kind() else { return };
        if !is_valid_this(node, ctx, self.cap_is_constructor) {
            ctx.diagnostic(OxcDiagnostic::warn("Unexpected 'this'.").with_label(this.span));
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoInvalidThis>();
}
