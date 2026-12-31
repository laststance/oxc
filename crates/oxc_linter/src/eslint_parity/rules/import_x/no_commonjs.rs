use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{
        rules::import::no_commonjs::{CommonjsRule, Config},
        utils::import::Original,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoCommonjs(CommonjsRule);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports `require("a")`, `module.exports` and `exports.a`.
    ///
    /// ### Why is this bad?
    ///
    /// Tools can tell from `import` and `export` which parts of a module nobody uses. CommonJS code
    /// can do anything when it runs, so they have to keep all of it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const a = require("a");
    /// module.exports = a;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import a from "a";
    /// export default a;
    /// ```
    NoCommonjs,
    import_x,
    restriction,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow CommonJS `require` and `module.exports`.",
);

impl Rule for NoCommonjs {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        CommonjsRule::new(value).map(Self)
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::ImportX);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoCommonjs>();
}
