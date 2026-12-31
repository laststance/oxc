use schemars::JsonSchema;
use serde::Deserialize;

use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        import::Original,
        import_file::ImportContext,
        import_requests::{ModuleOptions, RequestFilter},
        import_type::ImportType,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoNodejsModules(Box<NodejsModulesRule>);

/// The body of the rule. `rules/import_x/no_nodejs_modules.rs` runs it too.
#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct NodejsModulesRule {
    /// Names of modules to allow, such as `path`.
    allow: Vec<String>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports imports of modules that are a part of Node.js, such as `fs`.
    ///
    /// ### Why is this bad?
    ///
    /// Browsers do not have these modules, so code for a website cannot use them.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import fs from "fs";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import a from "a";
    /// ```
    NoNodejsModules,
    import,
    restriction,
    config = NodejsModulesRule,
    version = "1.100.0",
    short_description = "Disallow imports of modules that are a part of Node.js.",
);

impl Rule for NoNodejsModules {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        NodejsModulesRule::new(value).map(|rule| Self(Box::new(rule)))
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::Import);
    }
}

impl NodejsModulesRule {
    /// # Errors
    /// Returns an error for options of the wrong type.
    pub fn new(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    pub fn run(&self, ctx: &LintContext, original: Original) {
        let imports = ImportContext::new(ctx, original);
        let options = ModuleOptions { commonjs: true, ..ModuleOptions::default() };
        let Ok(filter) = RequestFilter::new(&options) else { return };
        for request in imports.requests() {
            let name = request.specifier;
            if filter.includes(request, original)
                && !self.allow.iter().any(|allowed| allowed == name)
                && imports.import_type(name) == ImportType::Builtin
            {
                ctx.diagnostic(
                    OxcDiagnostic::warn(format!("Do not import Node.js builtin module \"{name}\""))
                        .with_label(request.importer),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoNodejsModules>();
}
