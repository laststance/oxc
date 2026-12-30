use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct AvoidNamespaceImport(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    /// Modules that a namespace import may name.
    allow_list: Vec<String>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports `import * as a from`.
    ///
    /// ### Why is this bad?
    ///
    /// The import asks for everything in the module. A bundler can then often not remove the parts
    /// that nobody uses.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import * as a from "a";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import { value } from "a";
    /// ```
    AvoidNamespaceImport,
    import_x,
    restriction,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow namespace imports.",
);

impl Rule for AvoidNamespaceImport {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::ImportNamespaceSpecifier(specifier) = node.kind() else { return };
        let AstKind::ImportDeclaration(import) = ctx.nodes().parent_kind(node.id()) else { return };
        let source = import.source.value.as_str();
        let is_allowed = self.0.allow_list.iter().any(|name| Some(name.as_str()) == source);
        if !import.import_kind.is_type() && !is_allowed {
            ctx.diagnostic(
                OxcDiagnostic::warn(
                    "Avoid namespace imports, it leads to unused imports and prevents treeshaking.",
                )
                .with_label(specifier.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<AvoidNamespaceImport>();
}
