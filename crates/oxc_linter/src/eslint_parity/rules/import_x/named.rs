use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{rules::import::named::NamedRule, utils::import::Original},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct Named(NamedRule);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports a name in an import that the module does not export.
    ///
    /// ### Why is this bad?
    ///
    /// The import is `undefined`, or the program does not start at all.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// // a.js: export const value = 1;
    /// import { valeu } from "./a";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// // a.js: export const value = 1;
    /// import { value } from "./a";
    /// ```
    Named,
    import_x,
    correctness,
    config = NamedRule,
    version = "1.100.0",
    short_description = "Require that every imported name has an export behind it.",
);

impl Rule for Named {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        NamedRule::new(value).map(Self)
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::ImportX);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<Named>();
}
