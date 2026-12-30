use oxc_ast::{
    AstKind,
    ast::{ImportDeclarationSpecifier, ImportOrExportKind, ModuleExportName, TSModuleReference},
};
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};
use serde::Deserialize;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{
        source_code::is_whitespace,
        utils::typescript_extends_b::{
            ImportedName, ModuleMatcher, ModuleUse, PatternOption, RestrictedImports,
            RestrictedImportsOptions,
        },
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoRestrictedImports(Box<Config>);

#[derive(Debug, Default, Clone)]
struct Config {
    imports: RestrictedImports,
    /// Modules that a declaration of types may take, whatever else the options say.
    type_modules: Vec<String>,
    type_patterns: Vec<ModuleMatcher>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows imports of the modules that the config lists.
    ///
    /// ### Why is this bad?
    ///
    /// A project may want one way to reach a thing, or no way at all.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule with `["lodash"]`:
    /// ```ts
    /// import _ from 'lodash';
    /// ```
    ///
    /// Examples of **correct** code for this rule with the same options:
    /// ```ts
    /// import debounce from 'lodash-es/debounce';
    /// ```
    NoRestrictedImports,
    typescript,
    restriction,
    tokens,
    config = RestrictedImportsOptions,
    version = "1.100.0",
    short_description = "Disallow specified modules when loaded by `import`.",
);

impl Rule for NoRestrictedImports {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let options = value.as_array().map_or(&[][..], Vec::as_slice);
        let imports = RestrictedImports::from_options(options).map_err(serde::de::Error::custom)?;
        let (type_modules, type_patterns) =
            allowed_type_imports(options).map_err(serde::de::Error::custom)?;
        Ok(Self(Box::new(Config { imports, type_modules, type_patterns })))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if self.0.imports.is_empty() {
            return;
        }
        match node.kind() {
            AstKind::ImportDeclaration(import) => {
                let names: Vec<ImportedName> = import
                    .specifiers
                    .iter()
                    .flatten()
                    .map(|specifier| {
                        let (name, is_type_only) = match specifier {
                            ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => {
                                ("default".to_string(), false)
                            }
                            ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) => {
                                ("*".to_string(), false)
                            }
                            ImportDeclarationSpecifier::ImportSpecifier(it) => (
                                export_name(&it.imported),
                                it.import_kind == ImportOrExportKind::Type,
                            ),
                        };
                        ImportedName { name, span: specifier.span(), is_type_only }
                    })
                    .collect();
                let is_type_only = import.import_kind == ImportOrExportKind::Type
                    || !names.is_empty() && names.iter().all(|name| name.is_type_only);
                let module = import.source.value.display().to_string();
                self.check(&module, import.span, names, is_type_only, ctx);
            }
            AstKind::ExportFromDeclaration(export) => {
                let names: Vec<ImportedName> = export
                    .specifiers
                    .iter()
                    .map(|specifier| ImportedName {
                        name: export_name(&specifier.local),
                        span: specifier.span,
                        is_type_only: specifier.export_kind == ImportOrExportKind::Type,
                    })
                    .collect();
                let is_type_only = export.export_kind == ImportOrExportKind::Type
                    || !names.is_empty() && names.iter().all(|name| name.is_type_only);
                let module = export.source.value.display().to_string();
                self.check(&module, export.span, names, is_type_only, ctx);
            }
            AstKind::ExportAllDeclaration(export) => {
                // The original takes the second token for the `*`, also in `export type *`
                let Some(star) = ctx.source_code().tokens_in(export.span).get(1) else { return };
                let names = vec![ImportedName {
                    name: "*".to_string(),
                    span: star.span(),
                    is_type_only: false,
                }];
                let used = ModuleUse {
                    module: export
                        .source
                        .value
                        .display()
                        .to_string()
                        .trim_matches(is_whitespace)
                        .to_string(),
                    span: export.span,
                    names,
                    is_type_only: export.export_kind == ImportOrExportKind::Type,
                };
                // Types get no extra pass here
                self.0.imports.check(&used, ctx);
            }
            AstKind::TSImportEqualsDeclaration(import) => {
                let TSModuleReference::ExternalModuleReference(reference) =
                    &import.module_reference
                else {
                    return;
                };
                // The original reads it as `import id from "module"`
                let names = vec![ImportedName {
                    name: "default".to_string(),
                    span: import.id.span,
                    is_type_only: false,
                }];
                let is_type_only = import.import_kind == ImportOrExportKind::Type;
                self.check(
                    &reference.expression.value.display().to_string(),
                    import.span,
                    names,
                    is_type_only,
                    ctx,
                );
            }
            _ => {}
        }
    }
}

/// Modules that `allowTypeImports` entries name, for the check of the TypeScript rule.
fn allowed_type_imports(
    options: &[serde_json::Value],
) -> Result<(Vec<String>, Vec<ModuleMatcher>), String> {
    let object = options
        .first()
        .filter(|first| first.get("paths").is_some() || first.get("patterns").is_some());
    let paths = match object {
        Some(object) => object.get("paths").and_then(|paths| paths.as_array()),
        None => None,
    };
    let paths = paths.map_or(if object.is_some() { &[][..] } else { options }, Vec::as_slice);
    let modules = paths
        .iter()
        .filter(|path| allows_types(path))
        .filter_map(|path| Some(path.get("name")?.as_str()?.to_string()))
        .collect();
    let mut patterns = vec![];
    for pattern in object
        .and_then(|object| object.get("patterns")?.as_array())
        .into_iter()
        .flatten()
        .filter(|pattern| allows_types(pattern))
    {
        let pattern = PatternOption::deserialize(pattern).map_err(|error| error.to_string())?;
        patterns.extend(pattern.matchers()?);
    }
    Ok((modules, patterns))
}

fn allows_types(entry: &serde_json::Value) -> bool {
    entry.get("allowTypeImports").and_then(serde_json::Value::as_bool) == Some(true)
}

impl NoRestrictedImports {
    fn check(
        &self,
        module: &str,
        span: Span,
        names: Vec<ImportedName>,
        is_type_only: bool,
        ctx: &LintContext,
    ) {
        let module = module.trim_matches(is_whitespace).to_string();
        // `allowTypeImports` of one entry lets types pass all other entries too
        if is_type_only
            && (self.0.type_modules.contains(&module)
                || self.0.type_patterns.iter().any(|pattern| pattern.is_match(&module)))
        {
            return;
        }
        self.0.imports.check(&ModuleUse { module, span, names, is_type_only }, ctx);
    }
}

fn export_name(name: &ModuleExportName) -> String {
    name.name().to_string()
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoRestrictedImports>();
}
