use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{rules::import::no_empty_named_blocks::check, utils::import::Original},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoEmptyNamedBlocks;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports an import with empty braces.
    ///
    /// ### Why is this bad?
    ///
    /// The braces do nothing. They are most often left over after somebody removed the last name.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import a, {} from "a";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import a from "a";
    /// ```
    NoEmptyNamedBlocks,
    import_x,
    suspicious,
    tokens,
    fix_suggestion,
    version = "1.100.0",
    short_description = "Disallow empty braces in an import.",
);

impl Rule for NoEmptyNamedBlocks {
    fn run_once(&self, ctx: &LintContext) {
        check(ctx, Original::ImportX);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoEmptyNamedBlocks>();
}
