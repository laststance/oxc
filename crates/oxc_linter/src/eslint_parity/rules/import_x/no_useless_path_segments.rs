use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{
        rules::import::no_useless_path_segments::UselessPathSegmentsRule, utils::import::Original,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUselessPathSegments(UselessPathSegmentsRule);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports an import path that is longer than it has to be.
    ///
    /// ### Why is this bad?
    ///
    /// Paths such as `./../pages/about/` take longer to read, and two spellings of one file are hard
    /// to search for.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import "./../pages/about.js";
    /// import "./pages//about";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import "../pages/about.js";
    /// import "./pages/about";
    /// ```
    NoUselessPathSegments,
    import_x,
    style,
    fix,
    config = UselessPathSegmentsRule,
    version = "1.100.0",
    short_description = "Disallow unnecessary segments in import paths.",
);

impl Rule for NoUselessPathSegments {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        UselessPathSegmentsRule::new(value).map(Self)
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::ImportX);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUselessPathSegments>();
}
