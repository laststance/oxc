use schemars::JsonSchema;
use serde::Deserialize;

use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::import_module_info::surface_of,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct AvoidBarrelFiles {
    /// A file with more exports than this can be a barrel file.
    amount_of_exports_to_consider_module_as_barrel: f64,
}

impl Default for AvoidBarrelFiles {
    fn default() -> Self {
        Self { amount_of_exports_to_consider_module_as_barrel: 3.0 }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports a file that mostly exports what other files declare, which is called a barrel file.
    ///
    /// ### Why is this bad?
    ///
    /// Whoever imports one name of such a file loads all of the files behind it. Tests and builds
    /// get slower with each of them.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// export { a } from "./a";
    /// export { b } from "./b";
    /// export { c } from "./c";
    /// export { d } from "./d";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// export const a = 1;
    /// export const b = 2;
    /// ```
    AvoidBarrelFiles,
    import_x,
    restriction,
    config = AvoidBarrelFiles,
    version = "1.100.0",
    short_description = "Disallow files that mostly export what other files declare.",
);

impl Rule for AvoidBarrelFiles {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        let program = ctx.nodes().program();
        let most_exports = self.amount_of_exports_to_consider_module_as_barrel;
        if surface_of(&program.body, false).is_barrel(most_exports) {
            ctx.diagnostic(
                OxcDiagnostic::warn("Avoid barrel files, they slow down performance, and cause large module graphs with modules that go unused.")
                    .with_label(program.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<AvoidBarrelFiles>();
}
