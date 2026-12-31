use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{rules::import::namespace::NamespaceRule, utils::import::Original},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct Namespace(NamespaceRule);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports `a.name` if `a` stands for a whole module that has no export of that name.
    ///
    /// ### Why is this bad?
    ///
    /// The value is `undefined`, which often shows up much later as another error.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// // a.js: export const value = 1;
    /// import * as a from "./a";
    /// a.valeu;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// // a.js: export const value = 1;
    /// import * as a from "./a";
    /// a.value;
    /// ```
    Namespace,
    import_x,
    correctness,
    config = NamespaceRule,
    version = "1.100.0",
    short_description = "Require that every used member of an imported module exists.",
);

impl Rule for Namespace {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        NamespaceRule::new(value).map(Self)
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::ImportX);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<Namespace>();
}
