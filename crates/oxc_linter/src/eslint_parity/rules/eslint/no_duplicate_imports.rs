use rustc_hash::FxHashMap;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::ImportDeclarationSpecifier};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{
        source_code::{is_line_break, is_whitespace},
        utils::js_text::js_text,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoDuplicateImports(NoDuplicateImportsConfig);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct NoDuplicateImportsConfig {
    /// Also count `export ... from`.
    include_exports: bool,
    /// Allow one type import next to the value import of a module.
    allow_separate_type_imports: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows two imports of one module that could be one.
    ///
    /// ### Why is this bad?
    ///
    /// One line per module is easier to read and to change.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import { merge } from "module";
    /// import { find } from "module";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import { merge, find } from "module";
    /// ```
    NoDuplicateImports,
    eslint,
    style,
    config = NoDuplicateImportsConfig,
    version = "1.100.0",
    short_description = "Disallow duplicate module imports.",
);

/// What a declaration takes from its module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    Named,
    Namespace,
    Default,
    ExportAll,
    SideEffect,
}

#[derive(Debug, Clone, Copy)]
struct Declaration {
    shape: Shape,
    is_type: bool,
    is_export: bool,
}

impl Declaration {
    fn can_merge_with(self, other: Self) -> bool {
        let (first, second) = (self.shape, other.shape);
        // `import type A` and `import type {B}` cannot be one declaration
        if self.is_type
            && other.is_type
            && matches!(
                (first, second),
                (Shape::Default, Shape::Named) | (Shape::Named, Shape::Default)
            )
        {
            return false;
        }
        let needs_export_all = |shape| !matches!(shape, Shape::ExportAll | Shape::SideEffect);
        if (first == Shape::ExportAll && needs_export_all(second))
            || (needs_export_all(first) && second == Shape::ExportAll)
        {
            return false;
        }
        !matches!(
            (first, second),
            (Shape::Namespace, Shape::Named) | (Shape::Named, Shape::Namespace)
        )
    }
}

impl NoDuplicateImports {
    /// Whether `node` could be one with an earlier import, or with an earlier export.
    fn repeats(&self, node: Declaration, seen: &[Declaration], of_exports: bool) -> bool {
        seen.iter().any(|previous| {
            previous.is_export == of_exports
                && !(self.0.allow_separate_type_imports && node.is_type != previous.is_type)
                && node.can_merge_with(*previous)
        })
    }
}

impl Rule for NoDuplicateImports {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<NoDuplicateImportsConfig>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext) {
        let mut modules: FxHashMap<String, Vec<Declaration>> = FxHashMap::default();
        // Namespaces can hold imports too, so every node counts
        for node in ctx.nodes() {
            let (source, shape, is_type, is_export, span) = match node.kind() {
                AstKind::ImportDeclaration(import) => {
                    let specifiers =
                        import.specifiers.as_ref().map_or(&[][..], |specifiers| specifiers);
                    let telling = specifiers
                        .iter()
                        .find(|specifier| {
                            !matches!(
                                specifier,
                                ImportDeclarationSpecifier::ImportDefaultSpecifier(_)
                            )
                        })
                        .or_else(|| specifiers.first());
                    let shape = match telling {
                        Some(ImportDeclarationSpecifier::ImportSpecifier(_)) => Shape::Named,
                        Some(ImportDeclarationSpecifier::ImportNamespaceSpecifier(_)) => {
                            Shape::Namespace
                        }
                        Some(ImportDeclarationSpecifier::ImportDefaultSpecifier(_)) => {
                            Shape::Default
                        }
                        None => Shape::SideEffect,
                    };
                    (&import.source, shape, import.import_kind.is_type(), false, import.span)
                }
                AstKind::ExportFromDeclaration(export) if self.0.include_exports => {
                    let shape =
                        if export.specifiers.is_empty() { Shape::SideEffect } else { Shape::Named };
                    (&export.source, shape, export.export_kind.is_type(), true, export.span)
                }
                AstKind::ExportAllDeclaration(export) if self.0.include_exports => {
                    let shape =
                        if export.exported.is_some() { Shape::Namespace } else { Shape::ExportAll };
                    (&export.source, shape, export.export_kind.is_type(), true, export.span)
                }
                _ => continue,
            };
            let value = js_text(source.value).into_owned();
            let module = value.trim_matches(|c| is_whitespace(c) || is_line_break(c)).to_string();
            if module.is_empty() {
                continue;
            }
            let declaration = Declaration { shape, is_type, is_export };
            let seen = modules.entry(module.clone()).or_default();
            // Without `includeExports` no export was kept, so only the first one can match
            let messages = if is_export {
                [(true, "export is duplicated"), (false, "export is duplicated as import")]
            } else {
                [(false, "import is duplicated"), (true, "import is duplicated as export")]
            };
            for (of_exports, message) in messages {
                if self.repeats(declaration, seen, of_exports) {
                    ctx.diagnostic(
                        OxcDiagnostic::warn(format!("'{module}' {message}.")).with_label(span),
                    );
                }
            }
            seen.push(declaration);
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoDuplicateImports>();
}
