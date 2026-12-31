use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{
        rules::import::extensions::{Config, ExtensionsRule},
        utils::import::Original,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct Extensions(Box<ExtensionsRule>);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires or disallows the extension of the file in an import path.
    ///
    /// ### Why is this bad?
    ///
    /// Node.js and browsers need the extension, and most bundlers do not. A project that mixes the
    /// two forms may fail in one of them.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import a from "./a.js";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import a from "./a";
    /// ```
    Extensions,
    import_x,
    restriction,
    fix_suggestion,
    config = Config,
    version = "1.100.0",
    short_description = "Require or disallow file extensions in import paths.",
);

impl Rule for Extensions {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        ExtensionsRule::new(value, Original::ImportX).map(|rule| Self(Box::new(rule)))
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::ImportX);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<Extensions>();
}
