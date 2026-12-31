use oxc_ast::{
    AstKind,
    ast::{ImportOrExportKind, TSModuleReference},
};
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{
        source_code::is_whitespace,
        utils::typescript_extends_b::{ModuleUse, RestrictedImports, RestrictedImportsOptions},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoRestrictedImports(Box<RestrictedImports>);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows imports of modules, or of names from them, that the options list.
    ///
    /// ### Why is this bad?
    ///
    /// Some modules should not be used in a project, for example because another one replaced them.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule with the option `"moment"`:
    /// ```js
    /// import moment from "moment";
    /// ```
    ///
    /// Examples of **correct** code for this rule with the option `"moment"`:
    /// ```js
    /// import { format } from "date-fns";
    /// ```
    NoRestrictedImports,
    eslint,
    restriction,
    tokens,
    config = RestrictedImportsOptions,
    version = "1.100.0",
    short_description = "Disallow specified modules when loaded by `import`.",
);

impl Rule for NoRestrictedImports {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let options = value.as_array().map_or(&[][..], Vec::as_slice);
        RestrictedImports::from_options(options)
            .map(|imports| Self(Box::new(imports)))
            .map_err(serde::de::Error::custom)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if self.0.is_empty() {
            return;
        }
        let mut used = match node.kind() {
            AstKind::ImportDeclaration(import) => ModuleUse::of_import(import),
            AstKind::ExportFromDeclaration(export) => ModuleUse::of_export(export),
            AstKind::ExportAllDeclaration(export) => {
                let Some(used) = ModuleUse::of_export_all(export, ctx) else { return };
                used
            }
            AstKind::TSImportEqualsDeclaration(import) => {
                let TSModuleReference::ExternalModuleReference(reference) =
                    &import.module_reference
                else {
                    return;
                };
                let used = ModuleUse {
                    module: reference.expression.value.display().to_string(),
                    span: import.span,
                    // The original only checks the module here
                    names: vec![],
                    is_type_only: import.import_kind == ImportOrExportKind::Type,
                };
                self.0.check(&used, ctx);
                return;
            }
            _ => return,
        };
        used.module = used.module.trim_matches(is_whitespace).to_string();
        self.0.check(&used, ctx);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoRestrictedImports>();
}
