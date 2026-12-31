use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{ExportDefaultDeclarationKind, Expression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{import::Original, import_statements::is_in_module_block},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoAnonymousDefaultExport(AnonymousExportRule);

/// The body of the rule. `rules/import_x/no_anonymous_default_export.rs` runs it too.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
#[expect(clippy::struct_excessive_bools, reason = "the package has these options")]
pub struct AnonymousExportRule {
    /// Allow `export default []`.
    allow_array: bool,
    /// Allow `export default () => {}`.
    allow_arrow_function: bool,
    /// Allow `export default a()`. The default is `true`.
    allow_call_expression: bool,
    /// Allow `export default class {}`.
    allow_anonymous_class: bool,
    /// Allow `export default function () {}`.
    allow_anonymous_function: bool,
    /// Allow `export default 1`.
    allow_literal: bool,
    /// Allow `export default {}`.
    allow_object: bool,
    /// Allow `export default new A()`.
    allow_new: bool,
}

impl Default for AnonymousExportRule {
    fn default() -> Self {
        Self {
            allow_array: false,
            allow_arrow_function: false,
            allow_call_expression: true,
            allow_anonymous_class: false,
            allow_anonymous_function: false,
            allow_literal: false,
            allow_object: false,
            allow_new: false,
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports a default export without a name.
    ///
    /// ### Why is this bad?
    ///
    /// The name helps to find the thing in the project, and shows up in error messages.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// export default function () {}
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// export default function run() {}
    /// ```
    NoAnonymousDefaultExport,
    import,
    restriction,
    config = AnonymousExportRule,
    version = "1.100.0",
    short_description = "Require a name for a default export.",
);

impl Rule for NoAnonymousDefaultExport {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        AnonymousExportRule::new(value).map(Self)
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::Import);
    }
}

impl AnonymousExportRule {
    /// # Errors
    /// Returns an error for options of the wrong type.
    pub fn new(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    pub fn run(&self, ctx: &LintContext, original: Original) {
        for node in ctx.nodes().iter() {
            let AstKind::ExportDefaultDeclaration(export) = node.kind() else { continue };
            if original == Original::ImportX && is_in_module_block(node.id(), ctx) {
                continue;
            }
            if let Some(message) = self.message_for(&export.declaration) {
                ctx.diagnostic(OxcDiagnostic::warn(message).with_label(export.span));
            }
        }
    }

    fn message_for(&self, declaration: &ExportDefaultDeclarationKind) -> Option<String> {
        let kind = match declaration {
            ExportDefaultDeclarationKind::FunctionDeclaration(function) => {
                // A function without a body is another kind of node
                let is_wrong = function.id.is_none() && function.body.is_some();
                return (is_wrong && !self.allow_anonymous_function)
                    .then(|| "Unexpected default export of anonymous function".to_string());
            }
            ExportDefaultDeclarationKind::ClassDeclaration(class) => {
                return (class.id.is_none() && !self.allow_anonymous_class)
                    .then(|| "Unexpected default export of anonymous class".to_string());
            }
            declaration => match declaration.as_expression()?.without_parentheses() {
                Expression::ArrayExpression(_) if !self.allow_array => "array",
                Expression::ArrowFunctionExpression(_) if !self.allow_arrow_function => {
                    "arrow function"
                }
                Expression::CallExpression(_) if !self.allow_call_expression => "call result",
                Expression::ObjectExpression(_) if !self.allow_object => "object",
                Expression::NewExpression(_) if !self.allow_new => "instance",
                Expression::TemplateLiteral(_) if !self.allow_literal => "literal",
                expression if expression.is_literal() && !self.allow_literal => "literal",
                _ => return None,
            },
        };
        Some(format!("Assign {kind} to a variable before exporting as module default"))
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoAnonymousDefaultExport>();
}
