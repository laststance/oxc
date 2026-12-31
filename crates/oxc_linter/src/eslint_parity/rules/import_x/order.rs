use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{
        rules::import::order::{Config, OrderRule},
        utils::import::Original,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct Order(Box<OrderRule>);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires imports to be in groups with a fixed order: modules of Node.js, packages, and then
    /// the project's own files.
    ///
    /// ### Why is this bad?
    ///
    /// A reader finds an import faster if every file has the same order. It also keeps two branches
    /// from adding the same import in two places.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import sibling from "./sibling";
    /// import fs from "fs";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import fs from "fs";
    /// import sibling from "./sibling";
    /// ```
    Order,
    import_x,
    style,
    tokens,
    fix,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce an order of imports.",
);

impl Rule for Order {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        OrderRule::new(value, Original::ImportX).map(|rule| Self(Box::new(rule)))
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::ImportX);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<Order>();
}
