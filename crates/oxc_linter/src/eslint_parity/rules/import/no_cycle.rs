use std::{collections::VecDeque, sync::Arc};

use rustc_hash::{FxHashMap, FxHashSet};
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::ImportDeclarationSpecifier};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        import::Original,
        import_export_map::ExportMap,
        import_file::ImportContext,
        import_module::Edge,
        import_module_info::ModuleInfo,
        import_requests::{ModuleOptions, Request, RequestFilter, RequestKind, is_type_only},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoCycle(Box<CycleRule>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
#[expect(clippy::struct_excessive_bools, reason = "the package has these options")]
pub struct Config {
    #[serde(flatten)]
    modules: ModuleOptions,
    /// Number of imports to follow, or `"∞"`.
    max_depth: Option<MaxDepth>,
    /// Leave packages alone.
    ignore_external: bool,
    /// Allow a cycle that has an `import()` in it.
    allow_unsafe_dynamic_cyclic_dependency: bool,
    /// Do not look for groups of files that import each other first. Only `import` has this.
    disable_scc: bool,
    /// Also report a cycle of `import type`. Only `import-x` has this.
    include_types: bool,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
enum MaxDepth {
    Number(usize),
    /// `∞`
    Text(#[expect(dead_code, reason = "no other text is valid")] String),
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports an import that leads back to the file itself over other files.
    ///
    /// ### Why is this bad?
    ///
    /// Two files that import each other cannot both run first. One of them sees `undefined` where it
    /// expects a value, and which one depends on where the program starts.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// // b.js: import "./a";
    /// // a.js:
    /// import { b } from "./b";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// // b.js: export const b = 1;
    /// // a.js:
    /// import { b } from "./b";
    /// ```
    NoCycle,
    import,
    restriction,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow files that import each other.",
);

impl Rule for NoCycle {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        CycleRule::new(value).map(|rule| Self(Box::new(rule)))
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::Import);
    }
}

/// The body of the rule. `rules/import_x/no_cycle.rs` runs it too.
#[derive(Debug, Clone)]
pub struct CycleRule {
    filter: RequestFilter,
    most_steps: usize,
    ignores_external: bool,
    allows_dynamic: bool,
    skips_groups: bool,
    includes_types: bool,
}

impl Default for CycleRule {
    fn default() -> Self {
        Self {
            filter: RequestFilter { esmodule: true, ..RequestFilter::default() },
            most_steps: usize::MAX,
            ignores_external: false,
            allows_dynamic: false,
            skips_groups: false,
            includes_types: false,
        }
    }
}

/// The specifiers on the way from one file to the next, with their lines.
type Route = Vec<(String, usize)>;

impl CycleRule {
    /// # Errors
    /// Returns an error for options of the wrong type, and for a pattern that is not valid.
    pub fn new(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let config = serde_json::from_value::<DefaultRuleConfig<Config>>(value)?.into_inner();
        Ok(Self {
            filter: RequestFilter::new(&config.modules)?,
            most_steps: match config.max_depth {
                Some(MaxDepth::Number(depth)) => depth,
                _ => usize::MAX,
            },
            ignores_external: config.ignore_external,
            allows_dynamic: config.allow_unsafe_dynamic_cyclic_dependency,
            skips_groups: config.disable_scc,
            includes_types: config.include_types,
        })
    }

    pub fn run(&self, ctx: &LintContext, original: Original) {
        let imports = ImportContext::new(ctx, original);
        let requests = imports.requests().iter().filter(|request| {
            self.filter.includes(request, original) && !self.is_ignored(request.specifier, &imports)
        });
        let is_dynamic = |request: &&Request| request.kind == RequestKind::ImportCall;
        let requests = requests.filter(|request| !self.allows_dynamic || !is_dynamic(request));
        match original {
            Original::Import => {
                let mut search =
                    Search { rule: self, imports: &imports, seen: FxHashSet::default() };
                requests
                    .filter(|request| !has_no_value(request, ctx))
                    .for_each(|request| search.check(request));
            }
            Original::ImportX => {
                let mut search = SearchX {
                    rule: self,
                    imports: &imports,
                    traversed: FxHashSet::default(),
                    checked: FxHashSet::default(),
                    routes: FxHashMap::default(),
                };
                let includes_types = self.includes_types;
                requests
                    .filter(|request| includes_types || !is_type_only(request, ctx, original))
                    .for_each(|request| search.check(request));
            }
        }
    }

    fn is_ignored(&self, specifier: &str, imports: &ImportContext) -> bool {
        self.ignores_external && imports.is_external_module(specifier, &imports.resolve(specifier))
    }
}

/// Whether `eslint-plugin-import` leaves the import out. It takes `import "a"` for one with types.
fn has_no_value(request: &Request, ctx: &LintContext) -> bool {
    let AstKind::ImportDeclaration(import) = ctx.nodes().kind(request.node) else { return false };
    request.is_type
        || import.specifiers.iter().flatten().all(|specifier| {
            matches!(specifier, ImportDeclarationSpecifier::ImportSpecifier(specifier)
                if specifier.import_kind.is_type())
        })
}

fn describe(route: &Route) -> String {
    let steps: Vec<String> = route.iter().map(|(name, line)| format!("{name}:{line}")).collect();
    steps.join("=>")
}

/// The search of `eslint-plugin-import`.
struct Search<'r, 'c, 'a> {
    rule: &'r CycleRule,
    imports: &'r ImportContext<'c, 'a>,
    /// Files that any import of the linted file has led to.
    seen: FxHashSet<String>,
}

impl Search<'_, '_, '_> {
    fn check(&mut self, request: &Request) {
        let imports = self.imports;
        let own_path = imports.path();
        let Some(imported) = imports.export_map(request.specifier) else { return };
        if imported.path == own_path {
            return;
        }
        let groups = (!self.rule.skips_groups).then(|| imports.groups_of(own_path));
        // Files of another group cannot lead back here
        let is_in_group = |path: &str| {
            groups.as_ref().is_none_or(|groups| groups.get(own_path) == groups.get(path))
        };
        if !is_in_group(&imported.path) {
            return;
        }
        let mut queue: VecDeque<(Option<Arc<ExportMap>>, Route)> = VecDeque::new();
        queue.push_back((Some(imported), vec![]));
        while let Some((map, route)) = queue.pop_front() {
            let Some(map) = map.filter(|map| self.seen.insert(map.path.clone())) else { continue };
            for (path, edges) in map.edges_by_path(imports) {
                if !is_in_group(&path) || self.seen.contains(path.as_ref()) {
                    continue;
                }
                let edges = edges.into_iter().filter(|edge| {
                    !edge.is_type_only && !self.rule.is_ignored(&edge.target.specifier, imports)
                });
                let edges: Vec<&Edge> = edges.collect();
                if self.rule.allows_dynamic && edges.iter().any(|edge| edge.is_dynamic) {
                    // The original leaves out all other imports of this file as well
                    break;
                }
                if path.as_ref() == own_path && !edges.is_empty() {
                    let message = if route.is_empty() {
                        "Dependency cycle detected.".to_string()
                    } else {
                        format!("Dependency cycle via {}", describe(&route))
                    };
                    let diagnostic = OxcDiagnostic::warn(message).with_label(request.importer);
                    imports.ctx.diagnostic(diagnostic);
                    return;
                }
                if route.len() + 1 < self.rule.most_steps {
                    for edge in edges {
                        let mut route = route.clone();
                        route.push((edge.target.specifier.clone(), edge.line));
                        queue.push_back((imports.export_map_at(&path), route));
                    }
                }
            }
        }
    }
}

/// A way back to the linted file that an earlier import has found.
#[derive(Clone)]
struct Tail {
    route: Arc<Route>,
    start: usize,
}

impl Tail {
    fn len(&self) -> usize {
        self.route.len() - self.start
    }

    fn steps(&self) -> &[(String, usize)] {
        &self.route[self.start..]
    }
}

struct Cycle {
    route: Route,
    /// The files on the way, one more than steps in the route.
    paths: Vec<String>,
}

/// The search of `eslint-plugin-import-x`, which reports the shortest way.
struct SearchX<'r, 'c, 'a> {
    rule: &'r CycleRule,
    imports: &'r ImportContext<'c, 'a>,
    traversed: FxHashSet<String>,
    checked: FxHashSet<String>,
    routes: FxHashMap<String, Tail>,
}

/// One search from one import.
struct Round {
    queued: Vec<String>,
    is_cut: bool,
    shortest: Option<Cycle>,
    waiting: VecDeque<(Option<Arc<ModuleInfo>>, Cycle)>,
}

impl SearchX<'_, '_, '_> {
    fn check(&mut self, request: &Request) {
        let imports = self.imports;
        let Some(imported) = imports.module_info(request.specifier) else { return };
        let path = imported.path.clone();
        if path == imports.path()
            || self.traversed.contains(&path)
            || !self.checked.insert(path.clone())
        {
            return;
        }
        // Every known way is short enough, because the search only finds such ones
        if let Some(tail) = self.routes.get(&path) {
            self.report(request, tail.steps());
            return;
        }
        self.traversed.insert(path.clone());
        let first = Cycle { route: vec![], paths: vec![path.clone()] };
        let mut round = Round {
            queued: vec![path],
            is_cut: false,
            shortest: None,
            waiting: VecDeque::from([(Some(imported), first)]),
        };
        while let Some((_, next)) = round.waiting.front()
            && round.shortest.as_ref().is_none_or(|it| next.route.len() < it.route.len())
        {
            let Some((info, way)) = round.waiting.pop_front() else { break };
            if info.is_some_and(|info| self.follow(&info, &way, &mut round)) {
                round.shortest = Some(way);
                break;
            }
        }
        if round.is_cut || round.shortest.is_some() {
            for path in &round.queued {
                self.traversed.remove(path);
            }
        }
        let Some(Cycle { route, paths }) = round.shortest else { return };
        let route = Arc::new(route);
        for (start, path) in paths.into_iter().enumerate() {
            let tail = || Tail { route: Arc::clone(&route), start };
            self.routes.entry(path).or_insert_with(tail);
        }
        self.report(request, &route);
    }

    fn report(&self, request: &Request, route: &[(String, usize)]) {
        let message = if route.is_empty() {
            "Dependency cycle detected".to_string()
        } else {
            format!("Dependency cycle via \"{}\"", describe(&route.to_vec()))
        };
        self.imports.ctx.diagnostic(OxcDiagnostic::warn(message).with_label(request.importer));
    }

    /// Looks at the imports of one file.
    ///
    /// @returns Whether one of them is the linted file.
    fn follow(&mut self, info: &ModuleInfo, way: &Cycle, round: &mut Round) -> bool {
        let imports = self.imports;
        for (path, edges) in info.edges_by_path(imports) {
            if self.traversed.contains(path.as_ref()) {
                continue;
            }
            let edge = edges.into_iter().find(|edge| {
                let is_skipped = self.rule.is_ignored(&edge.target.specifier, imports)
                    || (edge.is_type_only && !self.rule.includes_types)
                    || (edge.is_dynamic && self.rule.allows_dynamic);
                !is_skipped
            });
            let Some(edge) = edge else { continue };
            if path.as_ref() == imports.path() {
                return true;
            }
            let mut next = Cycle { route: way.route.clone(), paths: way.paths.clone() };
            next.route.push((edge.target.specifier.clone(), edge.line));
            next.paths.push(path.to_string());
            if let Some(tail) = self.routes.get(path.as_ref())
                && way.route.len() + tail.len() + 2 <= self.rule.most_steps
            {
                let length = next.route.len() + tail.len();
                if round.shortest.as_ref().is_none_or(|it| length < it.route.len()) {
                    next.route.extend_from_slice(tail.steps());
                    round.shortest = Some(next);
                }
            } else if way.route.len() + 1 < self.rule.most_steps {
                self.traversed.insert(path.to_string());
                round.queued.push(path.to_string());
                round.waiting.push_back((imports.module_info_at(&path), next));
            } else {
                round.is_cut = true;
            }
        }
        false
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoCycle>();
}
