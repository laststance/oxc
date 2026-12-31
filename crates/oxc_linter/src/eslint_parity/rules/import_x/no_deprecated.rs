use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{rules::import::no_deprecated::check, utils::import::Original},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoDeprecated;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports an import, and each use of it, if a comment in the other module marks it with
    /// `@deprecated`.
    ///
    /// ### Why is this bad?
    ///
    /// The author of the module plans to remove it, so the code breaks with a later version.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// // a.js: /** @deprecated use b */ export const a = 1;
    /// import { a } from "./a";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// // a.js: export const b = 1;
    /// import { b } from "./a";
    /// ```
    NoDeprecated,
    import_x,
    suspicious,
    version = "1.100.0",
    short_description = "Disallow imports that their module marks as deprecated.",
);

impl Rule for NoDeprecated {
    fn run_once(&self, ctx: &LintContext) {
        check(ctx, Original::ImportX);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoDeprecated>();
}
