use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Map, Value};

use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        import::Original,
        import_file::ImportContext,
        import_requests::{ModuleOptions, RequestFilter, is_type_only},
        import_resolve::Resolved,
        minimatch::{GlobOptions, Minimatch},
        node_path::resolve,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoSelfPackageImport(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    /// Glob patterns of files that may do it, such as examples.
    allow_in_files: Vec<String>,
    /// Leave `import type` alone.
    ignore_type_imports: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports a file that imports its own package by name, through `exports` in `package.json`.
    ///
    /// ### Why is this bad?
    ///
    /// The import goes to the built package, which can be older than the source. It also often leads
    /// back to the file itself.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule in the package `my-package`:
    /// ```js
    /// import { value } from "my-package/value";
    /// ```
    ///
    /// Examples of **correct** code for this rule in the package `my-package`:
    /// ```js
    /// import { value } from "./value";
    /// ```
    NoSelfPackageImport,
    import_x,
    suspicious,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow a package from importing itself by name.",
);

impl Rule for NoSelfPackageImport {
    fn from_configuration(value: Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        let imports = ImportContext::new(ctx, Original::ImportX);
        if self.is_allowed(&imports) {
            return;
        }
        let Some((package, _)) = imports.settings.read_package_up(imports.path()) else { return };
        let Ok(package) = package.as_ref() else { return };
        let name = package.get("name").and_then(Value::as_str).unwrap_or_default();
        let exports = package.get("exports").filter(|exports| !exports.is_null());
        let Some(exports) = exports.filter(|_| !name.is_empty()) else { return };
        let options = ModuleOptions { commonjs: true, ..ModuleOptions::default() };
        let Ok(filter) = RequestFilter::new(&options) else { return };
        for request in imports.requests() {
            let specifier = request.specifier;
            // `my-package` and `my-package/a`, but not `my-package-b`
            let subpath = specifier
                .strip_prefix(name)
                .filter(|rest| rest.is_empty() || rest.starts_with('/'));
            if let Some(subpath) = subpath
                && filter.includes(request, Original::ImportX)
                && is_exported(exports, &format!(".{subpath}"))
                && !(self.0.ignore_type_imports && is_type_only(request, ctx, Original::ImportX))
                && !leads_elsewhere(specifier, name, &imports)
            {
                ctx.diagnostic(
                    OxcDiagnostic::warn(format!(
                        "'{specifier}' imports '{name}' through its own exports. Use a relative import instead."
                    ))
                    .with_label(request.source),
                );
            }
        }
    }
}

impl NoSelfPackageImport {
    fn is_allowed(&self, imports: &ImportContext) -> bool {
        let options = GlobOptions { dot: true, ..GlobOptions::default() };
        self.0.allow_in_files.iter().any(|glob| {
            let full = resolve(&imports.settings.cwd, glob);
            [glob, &full]
                .iter()
                .any(|glob| Minimatch::version_11(glob, options).matches(imports.path()))
        })
    }
}

/// Whether the specifier leads to another package of the same name, or to a part of Node.js.
fn leads_elsewhere(specifier: &str, name: &str, imports: &ImportContext) -> bool {
    match imports.resolve(specifier) {
        Resolved::Core => true,
        Resolved::NotFound => false,
        Resolved::Path(path) => {
            imports.settings.named_package_of(&path).is_some_and(|(real_name, _)| real_name != name)
        }
    }
}

/// Whether `exports` of `package.json` offers a path such as `./a`.
fn is_exported(exports: &Value, subpath: &str) -> bool {
    let mut single = Map::new();
    let paths = exports.as_object();
    let count = paths.map_or(0, |map| map.keys().filter(|key| key.starts_with('.')).count());
    let map = match paths {
        Some(map) if count > 0 => {
            if count < map.len() {
                // Conditions and paths next to each other are a mistake
                return false;
            }
            map
        }
        // One target, or conditions for it, stands for the package itself
        _ => {
            single.insert(".".to_string(), exports.clone());
            &single
        }
    };
    if !subpath.contains('*')
        && !subpath.ends_with('/')
        && let Some(target) = map.get(subpath)
    {
        return has_target(target);
    }
    let Some(key) = find_pattern(map, subpath) else { return false };
    let star = key.find('*').unwrap_or(0);
    let matched = &subpath[star..subpath.len() - (key.len() - star - 1)];
    !has_invalid_part(matched) && has_target(&map[key])
}

/// Finds the key with `*` that fits a path best.
fn find_pattern<'m>(map: &'m Map<String, Value>, subpath: &str) -> Option<&'m str> {
    let mut best: Option<(&str, usize)> = None;
    for key in map.keys() {
        let Some((before, after)) = key.split_once('*').filter(|(_, after)| !after.contains('*'))
        else {
            continue;
        };
        let matches = subpath.starts_with(before)
            && subpath != before
            && (after.is_empty() || (subpath.ends_with(after) && subpath.len() >= key.len()));
        let is_better = best.is_none_or(|(known, length)| {
            before.len() > length || (before.len() == length && key.len() > known.len())
        });
        if matches && is_better {
            best = Some((key, before.len()));
        }
    }
    best.map(|(key, _)| key)
}

/// Whether the value of a key names a file, under any condition.
fn has_target(target: &Value) -> bool {
    match target {
        Value::String(path) => path
            .strip_prefix("./")
            .is_some_and(|rest| !path.ends_with('/') && !has_invalid_part(rest)),
        Value::Array(targets) => targets.iter().any(has_target),
        Value::Object(targets) => targets.values().any(has_target),
        _ => false,
    }
}

fn has_invalid_part(path: &str) -> bool {
    path.split(['/', '\\']).any(|part| {
        let part = decode(part).unwrap_or_else(|| part.to_string());
        matches!(part.as_str(), "." | "..") || part.eq_ignore_ascii_case("node_modules")
    })
}

/// `decodeURIComponent`, or `None` where that would throw.
fn decode(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((first, after)) = rest.split_first() {
        rest = after;
        if *first != b'%' {
            bytes.push(*first);
            continue;
        }
        let digits = std::str::from_utf8(rest.get(..2)?).ok()?;
        if !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        bytes.push(u8::from_str_radix(digits, 16).ok()?);
        rest = &rest[2..];
    }
    String::from_utf8(bytes).ok()
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoSelfPackageImport>();
}
