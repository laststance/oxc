use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{rules::import::no_named_as_default_member::check, utils::import::Original},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoNamedAsDefaultMember;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports `a.value` if `a` is a default import and the module also exports `value` by name.
    ///
    /// ### Why is this bad?
    ///
    /// The default export and the module are two different things. Such code often means the named
    /// export, and only works while a build tool mixes the two.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// // a.js: export default {}; export const value = 2;
    /// import a from "./a";
    /// a.value;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// // a.js: export default {}; export const value = 2;
    /// import { value } from "./a";
    /// value;
    /// ```
    NoNamedAsDefaultMember,
    import_x,
    suspicious,
    version = "1.100.0",
    short_description = "Disallow access to a named export through the default import.",
);

impl Rule for NoNamedAsDefaultMember {
    fn run_once(&self, ctx: &LintContext) {
        check(ctx, Original::ImportX);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoNamedAsDefaultMember>();
}
