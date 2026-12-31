use std::fs;

use schemars::JsonSchema;
use serde::Deserialize;

use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        import::Original,
        import_file::ImportContext,
        import_requests::{Request, RequestFilter},
        import_type::ImportType,
        js_text::json_text,
        node_path::{self, dirname},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoUselessPathSegments(UselessPathSegmentsRule);

/// The body of the rule. `rules/import_x/no_useless_path_segments.rs` runs it too.
#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct UselessPathSegmentsRule {
    /// Check `require` calls too.
    commonjs: bool,
    /// Report `/index` at the end of a path.
    no_useless_index: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports an import path that is longer than it has to be.
    ///
    /// ### Why is this bad?
    ///
    /// Paths such as `./../pages/about/` take longer to read, and two spellings of one file are hard
    /// to search for.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import "./../pages/about.js";
    /// import "./pages//about";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import "../pages/about.js";
    /// import "./pages/about";
    /// ```
    NoUselessPathSegments,
    import,
    style,
    fix,
    config = UselessPathSegmentsRule,
    version = "1.100.0",
    short_description = "Disallow unnecessary segments in import paths.",
);

impl Rule for NoUselessPathSegments {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        UselessPathSegmentsRule::new(value).map(Self)
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::Import);
    }
}

/// Puts `./` in front of a path that does not start with a dot segment.
fn to_relative_path(path: &str) -> String {
    let path = path.strip_suffix('/').unwrap_or(path);
    if matches!(path.split('/').next(), Some("." | "..")) {
        path.to_string()
    } else {
        format!("./{path}")
    }
}

/// `/^[^?#]*\/index\.[^/?#]+$/`
fn is_index_with_any_extension(specifier: &str) -> bool {
    let Some((folder, file)) = specifier.rsplit_once('/') else { return false };
    file.strip_prefix("index.").is_some_and(|extension| !extension.is_empty())
        && !file.contains(['?', '#'])
        && !folder.contains(['?', '#'])
}

impl UselessPathSegmentsRule {
    /// # Errors
    /// Returns an error for options of the wrong type.
    pub fn new(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    pub fn run(&self, ctx: &LintContext<'_>, original: Original) {
        let imports = ImportContext::new(ctx, original);
        let filter =
            RequestFilter { commonjs: self.commonjs, esmodule: true, ..RequestFilter::default() };
        for request in imports.requests() {
            if filter.includes(request, original)
                && let Some(better) = self.find_better_path(request, &imports)
            {
                report(request.specifier, &better, request.source, ctx);
            }
        }
    }

    /// Whether the path ends in `/index`, or in that and one of the configured extensions.
    fn has_index(specifier: &str, imports: &ImportContext<'_, '_>) -> bool {
        if imports.original == Original::ImportX && specifier.contains(['?', '#']) {
            return false;
        }
        let file = specifier.rsplit_once('/').map_or("", |(_, file)| file);
        file.strip_prefix("index").is_some_and(|extension| {
            extension.is_empty()
                || imports.settings.extensions.iter().any(|known| known == extension)
        })
    }

    fn find_better_path(
        &self,
        request: &Request<'_>,
        imports: &ImportContext<'_, '_>,
    ) -> Option<String> {
        let specifier = request.specifier;
        if !specifier.starts_with('.') {
            return self.find_better_alias(specifier, imports);
        }
        let resolved = imports.resolve(specifier);
        let normal = to_relative_path(&node_path::normalize(specifier));
        // Two paths that both lead nowhere are equal as well
        if normal != specifier && resolved == imports.resolve(&normal) {
            return Some(normal);
        }

        if self.no_useless_index && Self::has_index(specifier, imports) {
            let folder = dirname(specifier);
            // `./foo` could also mean `./foo.js`
            let is_ambiguous = !matches!(folder, "." | "..")
                && imports.settings.extensions.iter().any(|extension| {
                    imports.resolve(&format!("{folder}{extension}")).path().is_some()
                });
            return Some(if is_ambiguous { format!("{folder}/") } else { folder.to_string() });
        }
        if self.no_useless_index
            && imports.original == Original::ImportX
            && resolved.path().is_some()
            && is_index_with_any_extension(specifier)
        {
            let folder = dirname(specifier);
            let better = [folder.to_string(), format!("{folder}/")];
            if let Some(better) = better.into_iter().find(|it| imports.resolve(it) == resolved) {
                return Some(better);
            }
        }

        if specifier.starts_with("./") {
            return None;
        }
        let shortest = node_path::relative(dirname(imports.path()), resolved.path()?);
        let parts: Vec<&str> = specifier.split('/').collect();
        let parents = parts.iter().filter(|part| **part == "..").count();
        let needed = shortest.split('/').filter(|part| *part == "..").count();
        let extra = parents.checked_sub(needed).filter(|extra| *extra > 0)?;
        let kept = parts.iter().take(needed).chain(parts.iter().skip(parents + extra));
        Some(to_relative_path(&kept.copied().collect::<Vec<_>>().join("/")))
    }

    /// Finds a shorter form of `@/pages/index.js`, which only `eslint-plugin-import-x` looks at.
    fn find_better_alias(
        &self,
        specifier: &str,
        imports: &ImportContext<'_, '_>,
    ) -> Option<String> {
        if imports.original == Original::Import
            || !self.no_useless_index
            // Node.js accepts no folder for `#app/pages`
            || specifier.starts_with('#')
            || !(Self::has_index(specifier, imports) || is_index_with_any_extension(specifier))
            || imports.import_type(specifier) != ImportType::Internal
        {
            return None;
        }
        let resolved = imports.resolve(specifier);
        let file = resolved.path()?;
        let folder = dirname(specifier);
        if !folder.contains('/')
            || file.contains("/node_modules/")
            || !is_below_alias_root(folder, file, imports)
        {
            return None;
        }
        let better = [folder.to_string(), format!("{folder}/")];
        better.into_iter().find(|specifier| imports.resolve(specifier) == resolved)
    }
}

/// Whether a file next to the folder has the same alias, so that the folder is not the alias.
#[expect(clippy::filetype_is_file, reason = "the original asks `isFile()`")]
fn is_below_alias_root(folder: &str, file: &str, imports: &ImportContext<'_, '_>) -> bool {
    let target = dirname(file);
    if node_path::basename(target) != node_path::basename(folder) {
        return false;
    }
    let (outer, prefix) = (dirname(target), dirname(folder));
    fs::read_dir(outer).into_iter().flatten().flatten().any(|entry| {
        let name = entry.file_name().to_string_lossy().into_owned();
        entry.file_type().is_ok_and(|kind| kind.is_file())
            && imports.resolve(&format!("{prefix}/{name}")).path()
                == Some(node_path::join(outer, &name).as_str())
    })
}

fn report(specifier: &str, better: &str, source: Span, ctx: &LintContext<'_>) {
    ctx.diagnostic_with_fix(
        OxcDiagnostic::warn(format!(
            "Useless path segments for \"{specifier}\", should be \"{better}\""
        ))
        .with_label(source),
        |fixer| fixer.replace(source, json_text(better)),
    );
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUselessPathSegments>();
}
