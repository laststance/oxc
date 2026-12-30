use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::typescript_b::is_definition_file,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoNamespace(Config);

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
struct Config {
    /// Whether to allow `declare` with custom TypeScript namespaces.
    allow_declarations: bool,
    /// Whether to allow namespaces in `.d.ts` files.
    allow_definition_files: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { allow_declarations: false, allow_definition_files: true }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows TypeScript namespaces.
    ///
    /// ### Why is this bad?
    ///
    /// Modules do the same job and every tool understands them.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// namespace foo {}
    /// module bar {}
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// declare module 'foo' {}
    /// declare global {}
    /// ```
    NoNamespace,
    typescript,
    restriction,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow TypeScript namespaces.",
);

impl Rule for NoNamespace {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::TSNamespaceDeclaration(declaration) = node.kind() else { return };
        // Oxc nests one declaration per part of `A.B`, ESTree has one
        if matches!(ctx.nodes().parent_kind(node.id()), AstKind::TSNamespaceDeclaration(_)) {
            return;
        }
        if self.0.allow_definition_files && is_definition_file(ctx) {
            return;
        }
        // A `declare` around the namespace counts too
        if self.0.allow_declarations
            && (declaration.declare
                || ctx.nodes().ancestor_kinds(node.id()).any(|kind| match kind {
                    AstKind::TSNamespaceDeclaration(outer) => outer.declare,
                    AstKind::TSExternalModuleDeclaration(outer) => outer.declare,
                    AstKind::TSGlobalDeclaration(outer) => outer.declare,
                    _ => false,
                }))
        {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn("ES2015 module syntax is preferred over namespaces.")
                .with_label(declaration.span()),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoNamespace>();
}
