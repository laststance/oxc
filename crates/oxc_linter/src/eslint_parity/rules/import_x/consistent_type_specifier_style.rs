use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{
        rules::import::consistent_type_specifier_style::{Style, TypeSpecifierRule},
        utils::import::Original,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct ConsistentTypeSpecifierStyle(TypeSpecifierRule);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires one of the two ways to import a type: `import type { A }` or `import { type A }`.
    ///
    /// ### Why is this bad?
    ///
    /// The two mean almost the same. A project that mixes them is harder to read.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// import { type A } from "a";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// import type { A } from "a";
    /// ```
    ConsistentTypeSpecifierStyle,
    import_x,
    style,
    tokens,
    fix,
    config = Style,
    version = "1.100.0",
    short_description = "Require one way to import a type.",
);

impl Rule for ConsistentTypeSpecifierStyle {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        TypeSpecifierRule::new(value).map(Self)
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::ImportX);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ConsistentTypeSpecifierStyle>();
}
