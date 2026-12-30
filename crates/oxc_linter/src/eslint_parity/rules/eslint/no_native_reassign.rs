use schemars::JsonSchema;
use serde::Deserialize;

use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    config::GlobalValue,
    context::LintContext,
    eslint_parity::utils::scope_manager::ScopeManager,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoNativeReassign(Box<NoNativeReassignConfig>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct NoNativeReassignConfig {
    /// Names of globals that code may assign to.
    exceptions: Vec<String>,
}



declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows assignments to built-in objects and to globals that the config marks as read-only.
    ///
    /// ### Why is this bad?
    ///
    /// A new value for a name such as `Object` or `undefined` breaks all other code that relies on
    /// it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// Object = null;
    /// undefined = 1;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// a = 1;
    /// var b = 1;
    /// b = 2;
    /// ```
    NoNativeReassign,
    eslint,
    correctness,
    config = NoNativeReassignConfig,
    version = "1.100.0",
    short_description = "Disallow assignments to native objects or read-only global variables.",
);

impl Rule for NoNativeReassign {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<NoNativeReassignConfig>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext) {
        // Only a script can declare a global itself. Elsewhere such a write has no declaration.
        let scoping = ctx.scoping();
        let can_write_global = !ctx.source_type().is_module()
            || scoping
                .root_unresolved_references()
                .values()
                .flatten()
                .any(|reference| scoping.get_reference(*reference).is_write());
        if !can_write_global {
            return;
        }
        let scopes = ScopeManager::new(ctx);
        for variable in &scopes.global_scope().variables {
            let variable = &scopes.variables[*variable];
            if variable.global != Some(GlobalValue::Readonly)
                || self.0.exceptions.iter().any(|name| name == variable.name)
            {
                continue;
            }
            let mut previous = None;
            for reference in &variable.references {
                let reference = &scopes.references[*reference];
                let node = reference.identifier.node;
                // `[Object = 1] = []` writes twice to one identifier
                if reference.is_write && !reference.is_init && previous != Some(node) {
                    ctx.diagnostic(
                        OxcDiagnostic::warn(format!(
                            "Read-only global '{}' should not be modified.",
                            variable.name
                        ))
                        .with_label(reference.identifier.span),
                    );
                }
                previous = Some(node);
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoNativeReassign>();
}
