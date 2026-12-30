use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{
        rules::import::first::{FirstRule, Order},
        utils::import::Original,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct First(FirstRule);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires all imports to stand at the top of a file.
    ///
    /// ### Why is this bad?
    ///
    /// Imports run before all other code, wherever they stand. An import further down looks as if
    /// the code above it ran first.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// run();
    /// import a from "a";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import a from "a";
    /// run();
    /// ```
    First,
    import_x,
    style,
    tokens,
    fix,
    config = Order,
    alias = "imports-first",
    version = "1.100.0",
    short_description = "Require imports at the top of a file.",
);

impl Rule for First {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        FirstRule::new(value).map(Self)
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::ImportX);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<First>();
}
