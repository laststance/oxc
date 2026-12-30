use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::import::Original,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoDynamicRequire(DynamicRequireRule);

/// The body of the rule. `rules/import_x/no_dynamic_require.rs` runs it too.
#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct DynamicRequireRule {
    /// Check `import()` as well.
    esmodule: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports `require` with something other than a plain text.
    ///
    /// ### Why is this bad?
    ///
    /// Bundlers and other tools do not run the code, so they cannot tell which file it loads.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// require(name);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// require("a");
    /// ```
    NoDynamicRequire,
    import,
    restriction,
    config = DynamicRequireRule,
    version = "1.100.0",
    short_description = "Require a plain text as the path in `require`.",
);

impl Rule for NoDynamicRequire {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        DynamicRequireRule::new(value).map(Self)
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::Import);
    }
}

impl DynamicRequireRule {
    /// # Errors
    /// Returns an error for options of the wrong type.
    pub fn new(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    pub fn run(&self, ctx: &LintContext, _original: Original) {
        for node in ctx.nodes().iter() {
            let (name, span) = match node.kind() {
                AstKind::CallExpression(call) => {
                    let is_require = matches!(call.callee.without_parentheses(),
                        Expression::Identifier(name) if name.name == "require");
                    let Some(first) = call.arguments.first().filter(|_| is_require) else {
                        continue;
                    };
                    if first.as_expression().is_some_and(is_static) {
                        continue;
                    }
                    ("require", call.span)
                }
                AstKind::ImportExpression(import)
                    if self.esmodule && !is_static(&import.source) =>
                {
                    ("import", import.span)
                }
                _ => continue,
            };
            let message = format!("Calls to {name}() should use string literals");
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
        }
    }
}

fn is_static(expression: &Expression) -> bool {
    match expression.without_parentheses() {
        Expression::TemplateLiteral(template) => template.expressions.is_empty(),
        expression => expression.is_literal(),
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoDynamicRequire>();
}
