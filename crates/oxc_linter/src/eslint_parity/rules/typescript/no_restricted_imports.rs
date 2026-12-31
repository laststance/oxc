use oxc_ast::{
    AstKind,
    ast::{ImportOrExportKind, TSModuleReference},
};
use oxc_macros::declare_oxc_lint;
use serde::Deserialize;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::typescript_extends_b::{
        ImportedName, ModuleMatcher, ModuleUse, PatternOption, RestrictedImports,
        RestrictedImportsOptions, trimmed_module,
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
            AstKind::ImportDeclaration(import) => self.check(&ModuleUse::of_import(import), ctx),
            AstKind::ExportFromDeclaration(export) => {
                self.check(&ModuleUse::of_export(export), ctx);
            }
            AstKind::ExportAllDeclaration(export) => {
                // Types get no extra pass here
                if let Some(used) = ModuleUse::of_export_all(export, ctx) {
                    self.0.imports.check(&used, ctx);
                }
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
                let used = ModuleUse {
                    module: trimmed_module(&reference.expression),
                    span: import.span,
                    names,
                    is_type_only: import.import_kind == ImportOrExportKind::Type,
                };
                self.check(&used, ctx);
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
    fn check(&self, used: &ModuleUse, ctx: &LintContext) {
        // `allowTypeImports` of one entry lets types pass all other entries too
        if used.is_type_only
            && (self.0.type_modules.contains(&used.module)
                || self.0.type_patterns.iter().any(|pattern| pattern.is_match(&used.module)))
        {
            return;
        }
        self.0.imports.check(used, ctx);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoRestrictedImports>();
}
