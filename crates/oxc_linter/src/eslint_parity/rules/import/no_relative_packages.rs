use cow_utils::CowUtils;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        import::{Original, json_string},
        import_file::ImportContext,
        import_requests::{ModuleOptions, Request, RequestFilter},
        import_type::ImportType,
        node_path::{basename, dirname, extname, join, relative},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoRelativePackages(Box<RelativePackagesRule>);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports a relative import that leads to a file of another package.
    ///
    /// ### Why is this bad?
    ///
    /// Such an import only works inside the monorepo. It breaks once a package is published, and it
    /// goes around what the other package exports.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import { value } from "../other-package";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import { value } from "other-package";
    /// ```
    NoRelativePackages,
    import,
    suspicious,
    fix,
    config = ModuleOptions,
    version = "1.100.0",
    short_description = "Disallow imports of other packages through relative paths.",
);

impl Rule for NoRelativePackages {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        RelativePackagesRule::new(value).map(|rule| Self(Box::new(rule)))
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::Import);
    }
}

/// The body of the rule. `rules/import_x/no_relative_packages.rs` runs it too.
#[derive(Debug, Clone)]
pub struct RelativePackagesRule(RequestFilter);

impl Default for RelativePackagesRule {
    fn default() -> Self {
        Self(RequestFilter { esmodule: true, ..RequestFilter::default() })
    }
}

impl RelativePackagesRule {
    /// # Errors
    /// Returns an error for options of the wrong type, and for a pattern that is not valid.
    pub fn new(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let options = serde_json::from_value::<DefaultRuleConfig<ModuleOptions>>(value)?;
        RequestFilter::new(&options.into_inner()).map(Self)
    }

    pub fn run(&self, ctx: &LintContext<'_>, original: Original) {
        let imports = ImportContext::new(ctx, original);
        for request in imports.requests() {
            if self.0.includes(request, original) {
                check(&imports, request);
            }
        }
    }
}

fn check(imports: &ImportContext<'_, '_>, request: &Request<'_>) {
    let specifier = request.specifier;
    if !matches!(
        imports.import_type(specifier),
        ImportType::Parent | ImportType::Index | ImportType::Sibling
    ) {
        return;
    }
    let resolved = imports.resolve(specifier);
    let Some(file) = resolved.path() else { return };
    let Some((package, manifest)) = imports.settings.named_package_of(file) else { return };
    let Some((own_package, _)) = imports.settings.named_package_of(imports.path()) else { return };
    if package == own_package {
        return;
    }
    let root = dirname(&manifest);
    let inside = relative(root, file);
    let better = match imports.original {
        Original::Import => {
            let name = basename(specifier);
            let name = if name == basename(root) { "" } else { name };
            Some(join(&join(&package, dirname(&inside)), name))
        }
        Original::ImportX => {
            let leads_to_file = |specifier: &str| {
                imports
                    .settings
                    .resolve(specifier, imports.path(), imports.path())
                    .is_ok_and(|resolved| resolved.path() == Some(file))
            };
            let path = join(&package, &path_in_package(specifier, &inside));
            [package, path].into_iter().find(|specifier| leads_to_file(specifier))
        }
    };
    let Some(better) = better else {
        imports.ctx.diagnostic(OxcDiagnostic::warn(format!(
            "Relative import from another package is not allowed. No safe package import could be determined for \"{specifier}\"."
        )).with_label(request.source));
        return;
    };
    let better_text = json_string(&better.cow_replace('\\', "/"));
    let shown = if imports.original == Original::ImportX {
        better.cow_replace('\\', "/").into_owned()
    } else {
        better
    };
    imports.ctx.diagnostic_with_fix(
        OxcDiagnostic::warn(format!(
            "Relative import from another package is not allowed. Use `{shown}` instead of `{specifier}`"
        ))
        .with_label(request.source),
        |fixer| fixer.replace(request.source, better_text),
    );
}

/// What a package import has to add to the package name to reach a file.
///
/// @param `inside` - Path of the file in its package.
fn path_in_package(specifier: &str, inside: &str) -> String {
    let folder = if inside.contains('/') { dirname(inside) } else { "" };
    let file = basename(inside);
    let mut name = file.strip_suffix(extname(file)).unwrap_or(file);
    let is_declaration = [".d.ts", ".d.cts", ".d.mts"].iter().any(|end| inside.ends_with(end));
    if is_declaration {
        name = name.strip_suffix(".d").unwrap_or(name);
    }
    let extension = extname(specifier);
    if !extension.is_empty() {
        let file = format!("{name}{extension}");
        return if folder.is_empty() { file } else { format!("{folder}/{file}") };
    }
    // An import of a folder leads to its index file
    if name == "index" && basename(specifier) != "index" {
        return folder.to_string();
    }
    join(folder, name)
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoRelativePackages>();
}
