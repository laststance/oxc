use std::sync::{Arc, OnceLock};

use cow_utils::CowUtils;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        import::Original,
        import_file::{ImportContext, is_outside},
        import_requests::RequestFilter,
        import_type::ImportType,
        is_glob::is_glob,
        minimatch::{GlobOptions, Minimatch},
        node_path::{relative, resolve},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoRestrictedPaths(Box<RestrictedPathsRule>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    /// Folders that must not import each other.
    zones: Vec<Zone>,
    /// Folder that relative paths in `zones` start from. The default is where the linter runs.
    base_path: Option<String>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
struct Zone {
    /// Folders or glob patterns of the files that the zone applies to.
    #[serde(default)]
    target: Paths,
    /// Folders or glob patterns that these files must not import from.
    #[serde(default)]
    from: Paths,
    /// Paths inside `from` that they may import.
    #[serde(default)]
    except: Vec<String>,
    /// Text to add to the message.
    message: Option<String>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
enum Paths {
    One(String),
    Many(Vec<String>),
}

impl Default for Paths {
    fn default() -> Self {
        Self::Many(vec![])
    }
}

impl Paths {
    fn as_slice(&self) -> &[String] {
        match self {
            Self::One(path) => std::slice::from_ref(path),
            Self::Many(paths) => paths,
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports an import from a folder that the config closes for the importing file.
    ///
    /// ### Why is this bad?
    ///
    /// Some parts of a project must not depend on others. A browser file that imports server code
    /// fails, or puts that code in the bundle.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule in `client/index.js`, with a zone from `./server`
    /// to `./client`:
    /// ```js
    /// import db from "../server/db";
    /// ```
    ///
    /// Examples of **correct** code for this rule in the same file:
    /// ```js
    /// import api from "./api";
    /// ```
    NoRestrictedPaths,
    import,
    restriction,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow imports between folders.",
);

impl Rule for NoRestrictedPaths {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        RestrictedPathsRule::new(value).map(|rule| Self(Box::new(rule)))
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::Import);
    }
}

/// The body of the rule. `rules/import_x/no_restricted_paths.rs` runs it too.
#[derive(Debug, Default, Clone)]
pub struct RestrictedPathsRule {
    config: Config,
    /// The zones with absolute paths, built for the first file.
    zones: Arc<OnceLock<Vec<ReadyZone>>>,
}

#[derive(Debug)]
struct ReadyZone {
    targets: Vec<PathPattern>,
    from: From,
    message: Option<String>,
}

#[derive(Debug)]
enum PathPattern {
    Glob(Minimatch),
    Folder(String),
}

impl PathPattern {
    fn matches(&self, path: &str) -> bool {
        match self {
            Self::Glob(glob) => glob.matches(path),
            Self::Folder(folder) => !is_outside(folder, path),
        }
    }
}

#[derive(Debug)]
enum From {
    /// Glob patterns next to folders, which is a mistake in the config.
    Mixed,
    /// `None` for `except` means that it holds something else than glob patterns.
    Globs { from: Vec<Minimatch>, except: Option<Vec<Exception>> },
    /// Each folder with its exceptions, as paths relative to it and as absolute ones.
    Folders(Vec<(String, Vec<(String, String)>)>),
}

/// Patterns that mean the same path, and whether they are negated.
type Exception = (Vec<Minimatch>, bool);

const WRONG_EXCEPTION: &str =
    "Restricted path exceptions must be descendants of the configured `from` path for that zone.";
const MIXED_GLOBS: &str = "Restricted path `from` must contain either only glob patterns or none";
const WRONG_GLOB: &str =
    "Restricted path exceptions must be glob patterns when `from` contains glob patterns";

impl RestrictedPathsRule {
    /// # Errors
    /// Returns an error for options of the wrong type.
    pub fn new(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let config = serde_json::from_value::<DefaultRuleConfig<Config>>(value)?.into_inner();
        Ok(Self { config, zones: Arc::default() })
    }

    fn zones(&self, cwd: &str, original: Original) -> &[ReadyZone] {
        self.zones.get_or_init(|| {
            let base = self.config.base_path.as_deref().filter(|path| !path.is_empty());
            let base = resolve(cwd, base.unwrap_or("."));
            self.config.zones.iter().map(|zone| ReadyZone::new(zone, &base, original)).collect()
        })
    }

    pub fn run(&self, ctx: &LintContext<'_>, original: Original) {
        let imports = ImportContext::new(ctx, original);
        let zones: Vec<&ReadyZone> = self
            .zones(&imports.settings.cwd, original)
            .iter()
            .filter(|zone| zone.targets.iter().any(|target| target.matches(imports.path())))
            .collect();
        if zones.is_empty() {
            return;
        }
        let filter = RequestFilter { commonjs: true, esmodule: true, ..RequestFilter::default() };
        for request in imports.requests() {
            if !filter.includes(request, original) {
                continue;
            }
            let resolved = imports.resolve(request.specifier);
            let Some(file) = resolved.path().filter(|path| !path.is_empty()) else { continue };
            for zone in &zones {
                for problem in zone.check(file, &imports) {
                    let text = problem.map_or_else(
                        || zone.message_for(request.specifier, original),
                        ToString::to_string,
                    );
                    ctx.diagnostic(OxcDiagnostic::warn(text).with_label(request.source));
                }
            }
        }
    }
}

impl ReadyZone {
    fn new(zone: &Zone, base: &str, original: Original) -> Self {
        let glob = |pattern: &str| original.glob(pattern, GlobOptions::default());
        let targets = zone.target.as_slice().iter().map(|target| {
            // A folder above the project can make this a glob pattern as well
            let target = resolve(base, target);
            if is_glob(&target) {
                PathPattern::Glob(glob(&target))
            } else {
                PathPattern::Folder(target)
            }
        });
        let paths = zone.from.as_slice();
        let globs = paths.iter().filter(|path| is_glob(path)).count();
        let from = if globs == 0 && !paths.is_empty() {
            From::Folders(
                paths
                    .iter()
                    .map(|path| {
                        let folder = resolve(base, path);
                        let except = zone.except.iter().map(|path| {
                            let path = resolve(&folder, path);
                            (relative(&folder, &path), path)
                        });
                        let except = except.collect();
                        (folder, except)
                    })
                    .collect(),
            )
        } else if globs == paths.len() {
            let except = zone.except.iter().all(|path| is_glob(path)).then(|| {
                zone.except.iter().map(|path| read_exception(path, base, original)).collect()
            });
            From::Globs {
                from: paths.iter().map(|path| glob(&resolve(base, path))).collect(),
                except,
            }
        } else {
            From::Mixed
        };
        Self { targets: targets.collect(), from, message: zone.message.clone() }
    }

    /// Gives one entry per report: a mistake in the config, or `None` for a forbidden import.
    fn check(&self, file: &str, imports: &ImportContext<'_, '_>) -> Vec<Option<&'static str>> {
        let mut mistakes = vec![];
        let mut forbidden = vec![];
        match &self.from {
            From::Mixed => mistakes.push(Some(MIXED_GLOBS)),
            From::Globs { from, except } => {
                let file = imports.settings.shown_path(file);
                for _ in from.iter().filter(|from| from.matches(file)) {
                    match except {
                        None => mistakes.push(Some(WRONG_GLOB)),
                        Some(except) => {
                            let is_allowed = except.iter().any(|(globs, is_negated)| {
                                globs.iter().any(|glob| glob.matches(file)) != *is_negated
                            });
                            if !is_allowed {
                                forbidden.push(None);
                            }
                        }
                    }
                }
            }
            From::Folders(folders) => {
                for (_, except) in folders.iter().filter(|(folder, _)| !is_outside(folder, file)) {
                    let is_wrong = except
                        .iter()
                        .any(|(relative, _)| imports.import_type(relative) == ImportType::Parent);
                    if is_wrong {
                        mistakes.push(Some(WRONG_EXCEPTION));
                    } else if !except.iter().any(|(_, path)| !is_outside(path, file)) {
                        forbidden.push(None);
                    }
                }
            }
        }
        mistakes.append(&mut forbidden);
        mistakes
    }

    fn message_for(&self, specifier: &str, original: Original) -> String {
        let extra = self.message.as_deref().filter(|message| !message.is_empty());
        let extra = extra.map_or_default(|message| format!(" {message}"));
        // ESLint fills in placeholders, and this original puts the text in the template itself
        let extra = if original == Original::Import {
            extra
                .cow_replace("{{importPath}}", specifier)
                .cow_replace("{{ importPath }}", specifier)
                .into_owned()
        } else {
            extra
        };
        format!("Unexpected path \"{specifier}\" imported in restricted zone.{extra}")
    }
}

/// Reads one item of `except`.
///
/// `eslint-plugin-import-x` tries the pattern as written and from `basePath`, and lets `**` go
/// through folders such as `.cache`.
fn read_exception(pattern: &str, base: &str, original: Original) -> Exception {
    if original == Original::Import {
        return (vec![original.glob(pattern, GlobOptions::default())], false);
    }
    let path = pattern.trim_start_matches('!');
    let options = GlobOptions { dot: true, ..GlobOptions::default() };
    let globs = [path.to_string(), resolve(base, path)];
    let is_negated = pattern.chars().take_while(|char| *char == '!').count() % 2 == 1;
    (globs.map(|glob| original.glob(&glob, options)).to_vec(), is_negated)
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoRestrictedPaths>();
}
