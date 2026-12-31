use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::ImportDeclarationSpecifier};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        import::Original,
        import_file::ImportContext,
        import_module_info::ModuleInfo,
        import_requests::{ModuleOptions, Request, RequestFilter},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct AvoidImportingBarrelFiles(Box<Config>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    /// Specifiers that may lead to a barrel file.
    allow_list: Vec<String>,
    /// Number of modules that an import may load.
    max_module_graph_size_allowed: f64,
    /// A file with more exports than this can be a barrel file.
    amount_of_exports_to_consider_module_as_barrel: f64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            allow_list: vec![],
            max_module_graph_size_allowed: 20.0,
            amount_of_exports_to_consider_module_as_barrel: 3.0,
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports an import of a barrel file that loads more modules than the options allow. A barrel
    /// file mostly exports what other files declare.
    ///
    /// ### Why is this bad?
    ///
    /// The import loads all files behind the barrel file, also if the code uses only one name. Tests
    /// and builds get slower with each of them.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import { Button } from "component-library";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import { Button } from "component-library/button";
    /// ```
    AvoidImportingBarrelFiles,
    import_x,
    restriction,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow imports of files that pass on many other modules.",
);

impl Rule for AvoidImportingBarrelFiles {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        let imports = ImportContext::new(ctx, Original::ImportX);
        let options = ModuleOptions { commonjs: true, ..ModuleOptions::default() };
        let Ok(filter) = RequestFilter::new(&options) else { return };
        let most_exports = self.0.amount_of_exports_to_consider_module_as_barrel;
        let most_modules = self.0.max_module_graph_size_allowed;
        for request in imports.requests() {
            if !filter.includes(request, Original::ImportX)
                || has_only_types(request, ctx)
                || self.0.allow_list.iter().any(|name| name == request.specifier)
            {
                continue;
            }
            let Some(info) = imports.module_info(request.specifier) else { continue };
            if info.error.is_some() || !info.surface.is_barrel(most_exports) {
                continue;
            }
            let count = count_modules(&info, most_modules, &imports);
            #[expect(clippy::cast_precision_loss, reason = "no project has that many files")]
            if count as f64 > most_modules {
                ctx.diagnostic(
                    OxcDiagnostic::warn(format!(
                        "The imported module \"{}\" is a barrel file, which leads to importing a module graph of at least {count} modules, which exceeds the maximum allowed size of {most_modules} modules",
                        request.specifier
                    ))
                    .with_label(request.source),
                );
            }
        }
    }
}

fn has_only_types(request: &Request, ctx: &LintContext) -> bool {
    request.is_type
        || match ctx.nodes().kind(request.node) {
            AstKind::ImportDeclaration(import) => {
                let specifiers = import.specifiers.as_ref().map_or(&[][..], |it| it.as_slice());
                !specifiers.is_empty()
                    && specifiers.iter().all(|specifier| {
                        matches!(specifier, ImportDeclarationSpecifier::ImportSpecifier(specifier)
                            if specifier.import_kind.is_type())
                    })
            }
            AstKind::ExportFromDeclaration(export) => {
                !export.specifiers.is_empty()
                    && export.specifiers.iter().all(|specifier| specifier.export_kind.is_type())
            }
            _ => false,
        }
}

/// Number of modules that an import loads. It stops once there are more than allowed.
fn count_modules(entry: &ModuleInfo, most_modules: f64, imports: &ImportContext) -> usize {
    let mut seen: FxHashSet<String> = FxHashSet::default();
    let mut queue = vec![imports.module_info_at(&entry.path)];
    #[expect(clippy::cast_precision_loss, reason = "no project has that many files")]
    while seen.len() as f64 <= most_modules
        && let Some(info) = queue.pop()
    {
        let Some(info) = info.filter(|info| seen.insert(info.path.clone())) else { continue };
        for edge in info.edges.iter().filter(|edge| !edge.is_type_only) {
            if let Some(path) = edge.target.path(&info.path, imports)
                && !seen.contains(path.as_ref())
            {
                queue.push(imports.module_info_at(&path));
            }
        }
    }
    seen.len()
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<AvoidImportingBarrelFiles>();
}
