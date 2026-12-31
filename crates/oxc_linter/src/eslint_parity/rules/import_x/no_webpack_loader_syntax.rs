use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{rules::import::no_webpack_loader_syntax::check, utils::import::Original},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoWebpackLoaderSyntax;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports an import with `!` in its path, which tells webpack how to load the file.
    ///
    /// ### Why is this bad?
    ///
    /// Only webpack understands it, so no other tool can run or check the file. The webpack config is the
    /// place for it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import styles from "style-loader!css-loader!./styles.css";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import styles from "./styles.css";
    /// ```
    NoWebpackLoaderSyntax,
    import_x,
    restriction,
    version = "1.100.0",
    short_description = "Disallow webpack loaders in import paths.",
);

impl Rule for NoWebpackLoaderSyntax {
    fn run_once(&self, ctx: &LintContext) {
        check(ctx, Original::ImportX);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoWebpackLoaderSyntax>();
}
