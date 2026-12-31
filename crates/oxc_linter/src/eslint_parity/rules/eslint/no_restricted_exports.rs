use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{Declaration, ExportDefaultDeclaration, ExportSpecifier, ModuleExportName},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ecma_regex::{EcmaRegex, deserialize_pattern},
        js_text::js_text,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
#[expect(clippy::struct_excessive_bools, reason = "these are the options of ESLint")]
pub struct RestrictDefaultExports {
    direct: bool,
    named: bool,
    default_from: bool,
    named_from: bool,
    namespace_from: bool,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    restricted_named_exports: FxHashSet<String>,
    #[serde(deserialize_with = "deserialize_pattern")]
    restricted_named_exports_pattern: Option<EcmaRegex>,
    restrict_default_exports: RestrictDefaultExports,
}

/// The shape of the options for the config schema.
#[derive(JsonSchema)]
#[schemars(rename = "NoRestrictedExports", rename_all = "camelCase", deny_unknown_fields)]
#[expect(dead_code, reason = "only the schema reads it")]
pub struct ConfigSchema {
    /// Names that may not be exported.
    restricted_named_exports: Option<Vec<String>>,
    /// Exported names that match may not be exported.
    restricted_named_exports_pattern: Option<String>,
    /// Which ways of exporting `default` are not allowed.
    restrict_default_exports: Option<RestrictDefaultExportsSchema>,
}

#[derive(JsonSchema)]
#[schemars(rename_all = "camelCase", deny_unknown_fields)]
#[expect(dead_code, reason = "only the schema reads it")]
pub struct RestrictDefaultExportsSchema {
    direct: Option<bool>,
    named: Option<bool>,
    default_from: Option<bool>,
    named_from: Option<bool>,
    namespace_from: Option<bool>,
}

#[derive(Debug, Default, Clone)]
pub struct NoRestrictedExports(Box<Config>);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows exports with the names that the options list.
    ///
    /// ### Why is this bad?
    ///
    /// A project can keep names such as `then` out of its modules, or keep them without a default
    /// export.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule with
    /// `{ "restrictedNamedExports": ["foo"] }`:
    /// ```js
    /// export const foo = 1;
    /// ```
    ///
    /// Examples of **correct** code for this rule with the same option:
    /// ```js
    /// export const bar = 1;
    /// ```
    NoRestrictedExports,
    eslint,
    nursery,
    config = ConfigSchema,
    version = "1.100.0",
    short_description = "Disallow specified names in exports.",
);

/// `astUtils.getModuleExportName`.
fn export_name(name: &ModuleExportName) -> String {
    match name {
        ModuleExportName::IdentifierName(name) => name.name.to_string(),
        ModuleExportName::IdentifierReference(name) => name.name.to_string(),
        ModuleExportName::StringLiteral(literal) => js_text(literal.value).into_owned(),
    }
}

fn report(message: String, span: Span, ctx: &LintContext) {
    ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
}

fn report_default(span: Span, ctx: &LintContext) {
    report("Exporting 'default' is restricted.".to_string(), span, ctx);
}

impl NoRestrictedExports {
    /// Reports a restricted name. Returns whether it did not, so that `default` can be checked.
    fn check_name(&self, name: &str, span: Span, ctx: &LintContext) -> bool {
        let config = &self.0;
        let matches = name != "default"
            && config
                .restricted_named_exports_pattern
                .as_ref()
                .is_some_and(|pattern| pattern.is_match(name));
        if matches || config.restricted_named_exports.contains(name) {
            report(
                format!("'{name}' is restricted from being used as an exported name."),
                span,
                ctx,
            );
            return false;
        }
        name == "default"
    }

    fn check_specifier(&self, specifier: &ExportSpecifier, has_source: bool, ctx: &LintContext) {
        let exported = &specifier.exported;
        if !self.check_name(&export_name(exported), exported.span(), ctx) {
            return;
        }
        let options = &self.0.restrict_default_exports;
        let is_restricted = if !has_source {
            options.named
        } else if export_name(&specifier.local) == "default" {
            options.default_from
        } else {
            options.named_from
        };
        if is_restricted {
            report_default(exported.span(), ctx);
        }
    }

    /// Checks the names of `export function a() {}`, `export class a {}` and `export const a = 1`.
    fn check_declaration(&self, declaration: &Declaration, ctx: &LintContext) {
        match declaration {
            // A function without a body is another node type in ESTree
            Declaration::FunctionDeclaration(function) if function.body.is_some() => {
                if let Some(id) = &function.id {
                    self.check_name(&id.name, id.span, ctx);
                }
            }
            Declaration::ClassDeclaration(class) => {
                if let Some(id) = &class.id {
                    self.check_name(&id.name, id.span, ctx);
                }
            }
            Declaration::VariableDeclaration(variables) => {
                let scopes = ctx.scope_manager();
                for &variable in scopes.declared_variables(variables.node_id.get()) {
                    let variable = &scopes.variables[variable];
                    // The first name that this declaration gives the variable
                    let name = variable
                        .defs
                        .iter()
                        .find(|definition| variables.span.contains_inclusive(definition.name));
                    if let Some(definition) = name {
                        self.check_name(variable.name, definition.name, ctx);
                    }
                }
            }
            _ => {}
        }
    }

    fn check_default_declaration(&self, declaration: &ExportDefaultDeclaration, ctx: &LintContext) {
        if self.0.restrict_default_exports.direct {
            report_default(declaration.span, ctx);
        }
    }
}

impl Rule for NoRestrictedExports {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::ExportAllDeclaration(declaration) => {
                if let Some(exported) = &declaration.exported
                    && self.check_name(&export_name(exported), exported.span(), ctx)
                    && self.0.restrict_default_exports.namespace_from
                {
                    report_default(exported.span(), ctx);
                }
            }
            AstKind::ExportDefaultDeclaration(declaration) => {
                self.check_default_declaration(declaration, ctx);
            }
            // ESTree calls all three `ExportNamedDeclaration`
            AstKind::ExportDeclaration(declaration) => {
                self.check_declaration(&declaration.declaration, ctx);
            }
            AstKind::ExportNamedDeclaration(declaration) => {
                for specifier in &declaration.specifiers {
                    self.check_specifier(specifier, false, ctx);
                }
            }
            AstKind::ExportFromDeclaration(declaration) => {
                for specifier in &declaration.specifiers {
                    self.check_specifier(specifier, true, ctx);
                }
            }
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoRestrictedExports>();
}
