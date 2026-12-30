use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{
        rules::import::no_dynamic_require::DynamicRequireRule, utils::import::Original,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoDynamicRequire(DynamicRequireRule);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports `require` with something other than a plain text.
    ///
    /// ### Why is this bad?
    ///
    /// Bundlers and other tools do not run the code, so they cannot tell which file it loads.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// require(name);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// require("a");
    /// ```
    NoDynamicRequire,
    import_x,
    restriction,
    config = DynamicRequireRule,
    version = "1.100.0",
    short_description = "Require a plain text as the path in `require`.",
);

impl Rule for NoDynamicRequire {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        DynamicRequireRule::new(value).map(Self)
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::ImportX);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoDynamicRequire>();
}
