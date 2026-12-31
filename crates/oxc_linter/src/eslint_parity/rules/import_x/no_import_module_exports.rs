use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{
        rules::import::no_import_module_exports::{Config, ImportModuleExportsRule},
        utils::import::Original,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoImportModuleExports(Box<ImportModuleExportsRule>);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports `import` statements in a file that uses `module.exports` or `exports`.
    ///
    /// The file that `main` in `package.json` names is left alone.
    ///
    /// ### Why is this bad?
    ///
    /// Babel and webpack read a file with `import` as an ES module. `module.exports` does not exist
    /// there, so the code fails when it runs.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import { stuff } from "starwars";
    /// module.exports = thing;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import { stuff } from "starwars";
    /// export default thing;
    /// ```
    NoImportModuleExports,
    import_x,
    suspicious,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow `import` statements next to `module.exports`.",
);

impl Rule for NoImportModuleExports {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        ImportModuleExportsRule::new(value, Original::ImportX).map(|rule| Self(Box::new(rule)))
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::ImportX);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoImportModuleExports>();
}
