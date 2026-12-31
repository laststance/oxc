use rustc_hash::FxHashMap;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;

use oxc_ast::{
    AstKind,
    ast::{
        AssignmentExpression, BindingPattern, CallExpression, Expression, ImportDeclaration,
        ImportDeclarationSpecifier, ModuleExportName, ObjectPropertyKind,
        TSImportEqualsDeclaration, TSModuleReference, VariableDeclarator,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        import::{Original, PatternOptions, key_identifier, program_span},
        import_exports::{is_module_exports, named_cjs_export},
        import_file::ImportContext,
        import_order::{
            Alphabetize, Category, Entry, EntryKind, ModuleKind, NewlineOptions, Newlines,
            Reporter, SortOrder, is_require_expression, rank_by_name, rank_selected_by_name,
        },
        minimatch::{GlobOptions, Minimatch},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct Order(Box<OrderRule>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    /// Kinds of imports in the order they should have. A list in the list puts several on one
    /// level.
    #[schemars(with = "Option<Vec<TextOrList>>")]
    groups: Option<Vec<Value>>,
    /// Kinds that `pathGroups` do not apply to. The default is `builtin`, `external` and `object`.
    path_groups_excluded_import_types: Option<Vec<String>>,
    /// Glob patterns that move imports next to a group.
    path_groups: Vec<PathGroup>,
    /// Treat each of `pathGroups` as a group of its own for empty lines. The default is `true`.
    distinct_group: Option<bool>,
    /// Empty lines between groups.
    #[serde(rename = "newlines-between")]
    newlines_between: NewlinesOption,
    /// Empty lines between groups of `import type`.
    #[serde(rename = "newlines-between-types")]
    newlines_between_types: Option<NewlinesOption>,
    /// Put empty lines around imports that take several lines.
    consolidate_islands: Islands,
    /// Sort `import type` by the same groups.
    sort_types_group: bool,
    /// Sort the names in braces.
    named: NamedOption,
    alphabetize: AlphabetizeOption,
    /// Check `import "a"` too. `import-x` also takes `"top"`, which wants them first.
    warn_on_unassigned_imports: UnassignedOption,
    /// Move imports past other code. Only `import-x` has this.
    force_fix: bool,
}

/// The form of `groups` for the documentation. The rule itself reports what does not fit.
#[expect(dead_code, reason = "only the schema uses it")]
#[derive(Debug, JsonSchema)]
#[serde(untagged)]
enum TextOrList {
    Text(String),
    List(Vec<String>),
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
struct PathGroup {
    pattern: String,
    /// Options of `minimatch`.
    #[serde(default)]
    pattern_options: Option<PatternOptions>,
    group: String,
    #[serde(default)]
    position: Option<Position>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Position {
    After,
    Before,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum NewlinesOption {
    #[default]
    Ignore,
    Always,
    AlwaysAndInsideGroups,
    Never,
}

impl NewlinesOption {
    fn mode(self) -> Newlines {
        match self {
            Self::Ignore => Newlines::Ignore,
            Self::Always => Newlines::Always,
            Self::AlwaysAndInsideGroups => Newlines::AlwaysAndInsideGroups,
            Self::Never => Newlines::Never,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum Islands {
    #[default]
    Never,
    InsideGroups,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(untagged)]
enum NamedOption {
    Flag(bool),
    Parts(NamedParts),
}

impl Default for NamedOption {
    fn default() -> Self {
        Self::Flag(false)
    }
}

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
struct NamedParts {
    /// The value for the parts that are not set.
    enabled: bool,
    import: Option<bool>,
    export: Option<bool>,
    require: Option<bool>,
    cjs_exports: Option<bool>,
    types: NamedTypes,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum NamedTypes {
    #[default]
    Mixed,
    TypesFirst,
    TypesLast,
}

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
struct AlphabetizeOption {
    order: OrderOption,
    order_import_kind: OrderOption,
    case_insensitive: bool,
}

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum OrderOption {
    #[default]
    Ignore,
    Asc,
    Desc,
}

impl OrderOption {
    fn order(self) -> SortOrder {
        match self {
            Self::Ignore => SortOrder::Ignore,
            Self::Asc => SortOrder::Ascending,
            Self::Desc => SortOrder::Descending,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(untagged)]
enum UnassignedOption {
    Flag(bool),
    Top(Top),
}

impl Default for UnassignedOption {
    fn default() -> Self {
        Self::Flag(false)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Top {
    Top,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires imports to be in groups with a fixed order: modules of Node.js, packages, and then
    /// the project's own files.
    ///
    /// ### Why is this bad?
    ///
    /// A reader finds an import faster if every file has the same order. It also keeps two branches
    /// from adding the same import in two places.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import sibling from "./sibling";
    /// import fs from "fs";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import fs from "fs";
    /// import sibling from "./sibling";
    /// ```
    Order,
    import,
    style,
    tokens,
    fix,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce an order of imports.",
);

impl Rule for Order {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        OrderRule::new(value, Original::Import).map(|rule| Self(Box::new(rule)))
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::Import);
    }
}

const TYPES: [&str; 9] =
    ["builtin", "external", "internal", "unknown", "parent", "sibling", "index", "object", "type"];
const TYPE: usize = 8;

/// The body of the rule. `rules/import_x/order.rs` runs it too.
#[derive(Debug, Default, Clone)]
pub struct OrderRule {
    config: Config,
    /// Rank of each of `TYPES`, or the mistake in `groups`.
    ranks: Ranks,
}

#[derive(Debug, Default, Clone)]
struct Ranks {
    groups: [f64; 9],
    has_type_group: bool,
    /// Patterns with the rank of their group and their distance from it.
    paths: Vec<(Minimatch, f64, f64)>,
    max_position: f64,
    error: Option<String>,
}

impl Ranks {
    fn new(config: &Config, original: Original) -> Self {
        let default = ["builtin", "external", "parent", "sibling", "index"];
        let default = default.map(Value::from);
        let groups = config.groups.as_deref().unwrap_or(&default);
        let mut ranks: [Option<f64>; 9] = [None; 9];
        let mut error = None;
        #[expect(clippy::cast_precision_loss, reason = "a list of groups is short")]
        for (index, group) in groups.iter().enumerate() {
            let names = match group {
                Value::Array(names) => names.as_slice(),
                name => std::slice::from_ref(name),
            };
            for name in names {
                let Some(at) = TYPES.iter().position(|known| name.as_str() == Some(known)) else {
                    error.get_or_insert_with(|| format!("Unknown type `{name}`"));
                    continue;
                };
                if ranks[at].is_some() {
                    error.get_or_insert_with(|| format!("`{}` is duplicated", TYPES[at]));
                }
                ranks[at] = Some((index * 2) as f64);
            }
        }
        #[expect(clippy::cast_precision_loss, reason = "a list of groups is short")]
        let last = (groups.len() * 2) as f64;
        let has_type_group = ranks[TYPE].is_some();
        let groups = ranks.map(|rank| rank.unwrap_or(last));
        let (positions, max_position) = positions_of(&config.path_groups);
        let paths = config.path_groups.iter().zip(positions).map(|(path, position)| {
            let glob_options = path.pattern_options.map_or_else(
                || GlobOptions { nocomment: true, ..GlobOptions::default() },
                GlobOptions::from,
            );
            let rank = TYPES.iter().position(|name| *name == path.group);
            (
                original.glob(&path.pattern, glob_options),
                rank.map_or(f64::NAN, |at| groups[at]),
                position,
            )
        });
        let paths = paths.collect();
        // Only `eslint-plugin-import-x` looks for mistakes
        let error = error
            .filter(|_| original == Original::ImportX)
            .map(|error| format!("Incorrect configuration of the rule: {error}"));
        Self { groups, has_type_group, paths, max_position, error }
    }

    /// Rank that `pathGroups` give to a specifier.
    fn of_path(&self, path: &str) -> Option<f64> {
        let (_, rank, position) = self.paths.iter().find(|(glob, ..)| glob.matches(path))?;
        Some(rank + position / self.max_position)
    }
}

/// Turns `before` and `after` into distances from the group, and gives the scale for them.
#[expect(clippy::cast_precision_loss, reason = "a list of groups is short")]
fn positions_of(paths: &[PathGroup]) -> (Vec<f64>, f64) {
    let mut counts: FxHashMap<(&str, Position), usize> = FxHashMap::default();
    for path in paths {
        if let Some(position) = path.position {
            *counts.entry((&path.group, position)).or_default() += 1;
        }
    }
    let mut seen: FxHashMap<(&str, Position), usize> = FxHashMap::default();
    let positions = paths.iter().map(|path| {
        let Some(position) = path.position else { return 0.0 };
        let key = (path.group.as_str(), position);
        let index = seen.entry(key).or_default();
        *index += 1;
        match position {
            Position::After => *index as f64,
            Position::Before => *index as f64 - 1.0 - counts[&key] as f64,
        }
    });
    let positions = positions.collect();
    let max = counts.values().copied().max().unwrap_or(1).max(1) as f64;
    (positions, if max > 10.0 { 10_f64.powf(max.log10().ceil()) } else { 10.0 })
}

/// Which lists of names get sorted.
struct NamedSettings {
    import: bool,
    export: bool,
    require: bool,
    cjs_exports: bool,
    types: NamedTypes,
}

impl Config {
    fn named(&self) -> NamedSettings {
        match self.named {
            NamedOption::Flag(flag) => NamedSettings {
                import: flag,
                export: flag,
                require: flag,
                cjs_exports: flag,
                types: NamedTypes::Mixed,
            },
            NamedOption::Parts(parts) => NamedSettings {
                import: parts.import.unwrap_or(parts.enabled),
                export: parts.export.unwrap_or(parts.enabled),
                require: parts.require.unwrap_or(parts.enabled),
                cjs_exports: parts.cjs_exports.unwrap_or(parts.enabled),
                types: parts.types,
            },
        }
    }

    fn alphabetize(&self) -> Alphabetize {
        Alphabetize {
            order: self.alphabetize.order.order(),
            order_import_kind: self.alphabetize.order_import_kind.order(),
            case_insensitive: self.alphabetize.case_insensitive,
        }
    }
}

/// Entries by the block they are in, in the order in which the blocks appear.
type Blocks = Vec<(NodeId, Vec<Entry>)>;

fn add_to_block(blocks: &mut Blocks, block: NodeId, entry: Entry) {
    match blocks.iter_mut().find(|(id, _)| *id == block) {
        Some((_, entries)) => entries.push(entry),
        None => blocks.push((block, vec![entry])),
    }
}

/// The rule at work on one file.
struct Visit<'c, 'a> {
    rule: &'c OrderRule,
    imports: ImportContext<'c, 'a>,
    reporter: Reporter<'c, 'a>,
    named: NamedSettings,
    alphabetize: Alphabetize,
    sorts_types: bool,
    found: Blocks,
    exports: Blocks,
}

impl OrderRule {
    /// # Errors
    /// Returns an error for options of the wrong type.
    pub fn new(value: Value, original: Original) -> Result<Self, serde_json::Error> {
        let config = serde_json::from_value::<DefaultRuleConfig<Config>>(value)?.into_inner();
        let ranks = Ranks::new(&config, original);
        Ok(Self { config, ranks })
    }

    pub fn run(&self, ctx: &LintContext<'_>, original: Original) {
        if self.ranks.max_position == 0.0 {
            // The default rule never went through `new`
            return Self::new(Value::Null, original).unwrap_or_default().run_ready(ctx, original);
        }
        self.run_ready(ctx, original);
    }

    fn run_ready(&self, ctx: &LintContext<'_>, original: Original) {
        if let Some(error) = &self.ranks.error {
            ctx.diagnostic(
                OxcDiagnostic::warn(error.clone()).with_label(program_span(ctx, original)),
            );
            return;
        }
        let mut visit = Visit {
            rule: self,
            imports: ImportContext::new(ctx, original),
            reporter: Reporter {
                ctx,
                original,
                source_code: ctx.source_code(),
                force_fix: self.config.force_fix,
            },
            named: self.config.named(),
            alphabetize: self.config.alphabetize(),
            sorts_types: self.ranks.has_type_group && self.config.sort_types_group,
            found: vec![],
            exports: vec![],
        };
        for node in ctx.nodes().iter() {
            visit.visit(node.kind(), node.id());
        }
        visit.finish();
    }
}

impl<'a> Visit<'_, 'a> {
    fn ctx(&self) -> &LintContext<'a> {
        self.reporter.ctx
    }

    /// `importKind` of a node without `type`. Parsers for plain JavaScript have no such field.
    fn module_kind(&self, is_type: bool) -> ModuleKind {
        if is_type {
            ModuleKind::Type
        } else if self.ctx().source_type().is_typescript() {
            ModuleKind::Value
        } else {
            ModuleKind::Unknown
        }
    }

    fn visit(&mut self, kind: AstKind<'a>, node: NodeId) {
        match kind {
            AstKind::ImportDeclaration(import) => self.visit_import(import, node),
            AstKind::TSImportEqualsDeclaration(import) => self.visit_import_equals(import, node),
            AstKind::CallExpression(call) => self.visit_call(call, node),
            AstKind::VariableDeclarator(declarator) if self.named.require => {
                self.visit_declarator(declarator);
            }
            AstKind::ExportNamedDeclaration(export) if self.named.export => {
                self.visit_export(&export.specifiers);
            }
            AstKind::ExportFromDeclaration(export) if self.named.export => {
                self.visit_export(&export.specifiers);
            }
            AstKind::AssignmentExpression(assignment) if self.named.cjs_exports => {
                self.visit_assignment(assignment, node);
            }
            _ => {}
        }
    }

    /// Rank of an import, or `None` for one that no group covers, such as an absolute path.
    fn rank_of(&self, specifier: &str, kind: EntryKind, import_kind: ModuleKind) -> Option<f64> {
        let ranks = &self.rule.ranks;
        let is_type = import_kind == ModuleKind::Type;
        let import_type = if kind == EntryKind::ImportObject {
            "object"
        } else if is_type && ranks.has_type_group && !self.sorts_types {
            "type"
        } else {
            self.imports.import_type(specifier).name()
        };
        let is_excluded = |name: &str| match &self.rule.config.path_groups_excluded_import_types {
            Some(excluded) => excluded.iter().any(|other| other == name),
            None => matches!(name, "builtin" | "external" | "object"),
        };
        let is_without_path =
            is_excluded(import_type) || (is_type && ranks.has_type_group && is_excluded("type"));
        let of_path = if is_without_path { None } else { ranks.of_path(specifier) };
        let of_type = || Some(ranks.groups[TYPES.iter().position(|name| *name == import_type)?]);
        let mut rank = of_path.or_else(of_type)?;
        if is_type && self.sorts_types {
            rank = ranks.groups[TYPE] + rank / 10.0;
        }
        // All `require` calls come after all imports
        Some(if kind == EntryKind::Require { rank + 100.0 } else { rank })
    }

    /// The statement that a fix moves: the closest one in a block.
    fn root_of(&self, node: NodeId) -> (NodeId, Span) {
        let nodes = self.ctx().nodes();
        let mut current = node;
        for parent in nodes.ancestors(node) {
            let has_body = matches!(
                parent.kind(),
                AstKind::Program(_)
                    | AstKind::BlockStatement(_)
                    | AstKind::FunctionBody(_)
                    | AstKind::StaticBlock(_)
                    | AstKind::TSModuleBlock(_)
                    | AstKind::ForStatement(_)
                    | AstKind::ForInStatement(_)
                    | AstKind::ForOfStatement(_)
                    | AstKind::WhileStatement(_)
                    | AstKind::DoWhileStatement(_)
                    | AstKind::LabeledStatement(_)
                    | AstKind::WithStatement(_)
            );
            if has_body {
                break;
            }
            current = parent.id();
        }
        (current, nodes.get_node(current).span())
    }

    #[expect(clippy::too_many_arguments, reason = "each caller has a different node type")]
    fn register(
        &mut self,
        block: NodeId,
        node: NodeId,
        specifier: &str,
        display_name: &str,
        kind: EntryKind,
        import_kind: ModuleKind,
        rank: Option<f64>,
    ) {
        let Some(rank) = rank else { return };
        let (root_id, root) = self.root_of(node);
        let span = self.ctx().nodes().get_node(node).span();
        // Only the declaration right around a `require` counts, not one further out
        let lines = if kind == EntryKind::Require {
            self.declaration_of(node).unwrap_or(span)
        } else {
            span
        };
        let source_code = &self.reporter.source_code;
        let entry = Entry {
            span,
            root,
            root_id,
            value: specifier.to_string(),
            display_name: display_name.to_string(),
            alias: None,
            kind,
            import_kind,
            is_type_export: false,
            rank,
            is_multiline: source_code.line_of(lines.start) != source_code.line_of(lines.end),
            is_unassigned: false,
        };
        add_to_block(&mut self.found, block, entry);
    }

    /// The parent of the parent, if that is a variable declaration.
    fn declaration_of(&self, node: NodeId) -> Option<Span> {
        let nodes = self.ctx().nodes();
        let mut parents = nodes
            .ancestor_kinds(node)
            .filter(|kind| !matches!(kind, AstKind::ParenthesizedExpression(_)));
        match parents.nth(1) {
            Some(AstKind::VariableDeclaration(declaration)) => Some(declaration.span),
            _ => None,
        }
    }

    fn visit_import(&mut self, import: &ImportDeclaration<'a>, node: NodeId) {
        let specifiers = import.specifiers.as_ref().map_or(&[][..], |it| it.as_slice());
        let unassigned = self.rule.config.warn_on_unassigned_imports;
        if specifiers.is_empty() && unassigned == UnassignedOption::Flag(false) {
            return;
        }
        let Some(specifier) = import.source.value.as_str() else { return };
        let import_kind = self.module_kind(import.import_kind.is_type());
        let goes_first = specifiers.is_empty() && self.wants_unassigned_first();
        let rank = if goes_first {
            Some(f64::NEG_INFINITY)
        } else {
            self.rank_of(specifier, EntryKind::Import, import_kind)
        };
        let block = self.ctx().nodes().parent_id(node);
        self.register(block, node, specifier, specifier, EntryKind::Import, import_kind, rank);
        if specifiers.is_empty()
            && rank.is_some()
            && let Some(entry) = self.found.iter_mut().find(|(id, _)| *id == block)
            && let Some(entry) = entry.1.last_mut()
        {
            entry.is_unassigned = true;
        }
        if !self.named.import {
            return;
        }
        let names = specifiers.iter().filter_map(|specifier| {
            let ImportDeclarationSpecifier::ImportSpecifier(specifier) = specifier else {
                return None;
            };
            let is_renamed = specifier.local.span.start != specifier.imported.span().start;
            Some(Name {
                span: specifier.span,
                node: specifier.node_id(),
                text: self.export_name(&specifier.imported),
                alias: is_renamed.then(|| specifier.local.name.to_string()),
                is_type: specifier.import_kind.is_type(),
                is_export: false,
            })
        });
        let names = names.collect();
        self.check_names(names);
    }

    fn wants_unassigned_first(&self) -> bool {
        self.reporter.original == Original::ImportX
            && self.rule.config.warn_on_unassigned_imports == UnassignedOption::Top(Top::Top)
    }

    /// Text of a name in braces. `eslint-plugin-import` does not read names in quotes.
    fn export_name(&self, name: &ModuleExportName<'a>) -> String {
        match name {
            ModuleExportName::StringLiteral(_) if self.reporter.original == Original::Import => {
                "undefined".to_string()
            }
            ModuleExportName::StringLiteral(name) => name.value.display().to_string(),
            ModuleExportName::IdentifierName(name) => name.name.to_string(),
            ModuleExportName::IdentifierReference(name) => name.name.to_string(),
        }
    }

    fn visit_import_equals(&mut self, import: &TSImportEqualsDeclaration<'a>, node: NodeId) {
        let block = self.ctx().nodes().parent_id(node);
        // `export import a = b.c` is an export
        if matches!(self.ctx().nodes().kind(block), AstKind::ExportDeclaration(_)) {
            return;
        }
        let import_kind = self.module_kind(import.import_kind.is_type());
        let (specifier, display_name, kind) = match &import.module_reference {
            TSModuleReference::ExternalModuleReference(reference) => {
                let Some(specifier) = reference.expression.value.as_str() else { return };
                (specifier, specifier, EntryKind::Import)
            }
            reference => ("", self.ctx().source_range(reference.span()), EntryKind::ImportObject),
        };
        let rank = self.rank_of(specifier, kind, import_kind);
        self.register(block, node, specifier, display_name, kind, import_kind, rank);
    }

    fn visit_call(&mut self, call: &CallExpression<'a>, node: NodeId) {
        let Expression::Identifier(callee) = call.callee.without_parentheses() else { return };
        let [argument] = call.arguments.as_slice() else { return };
        if callee.name != "require" {
            return;
        }
        let Some(Expression::StringLiteral(source)) =
            argument.as_expression().map(Expression::without_parentheses)
        else {
            return;
        };
        let Some(specifier) = source.value.as_str() else { return };
        let Some(block) = self.block_of_require(node) else { return };
        let rank = self.rank_of(specifier, EntryKind::Require, ModuleKind::Unknown);
        self.register(
            block,
            node,
            specifier,
            specifier,
            EntryKind::Require,
            ModuleKind::Unknown,
            rank,
        );
    }

    /// The program, if a top-level variable gets the value of the call.
    ///
    /// `require("a").b.c` and `require("a")()` count as well.
    fn block_of_require(&self, node: NodeId) -> Option<NodeId> {
        let nodes = self.ctx().nodes();
        let mut current = nodes.get_node(node).span();
        let mut parents = nodes
            .ancestors(node)
            .filter(|parent| !matches!(parent.kind(), AstKind::ParenthesizedExpression(_)))
            .peekable();
        while let Some(parent) = parents.peek() {
            let inner = match parent.kind() {
                AstKind::StaticMemberExpression(member) => &member.object,
                AstKind::ComputedMemberExpression(member) => &member.object,
                AstKind::PrivateFieldExpression(member) => &member.object,
                AstKind::CallExpression(call) => &call.callee,
                _ => break,
            };
            if inner.without_parentheses().span() != current {
                return None;
            }
            current = parent.span();
            parents.next();
        }
        let is_variable = matches!(parents.next()?.kind(), AstKind::VariableDeclarator(_))
            && matches!(parents.next()?.kind(), AstKind::VariableDeclaration(_));
        let block = parents.next()?;
        (is_variable && matches!(block.kind(), AstKind::Program(_))).then(|| block.id())
    }

    fn visit_declarator(&self, declarator: &VariableDeclarator<'a>) {
        let BindingPattern::ObjectPattern(pattern) = &declarator.id else { return };
        if !declarator.init.as_ref().is_some_and(is_require_expression) || pattern.rest.is_some() {
            return;
        }
        let names = pattern.properties.iter().map(|property| {
            let BindingPattern::BindingIdentifier(value) = &property.value else { return None };
            let (name, key) = key_identifier(&property.key)?;
            Some(Name {
                span: property.span,
                node: property.node_id(),
                text: name.to_string(),
                alias: (key.start != value.span.start).then(|| value.name.to_string()),
                is_type: false,
                is_export: false,
            })
        });
        if let Some(names) = names.collect() {
            self.check_names(names);
        }
    }

    fn visit_export(&self, specifiers: &[oxc_ast::ast::ExportSpecifier<'a>]) {
        let names = specifiers.iter().map(|specifier| {
            let is_renamed = specifier.local.span().start != specifier.exported.span().start;
            Name {
                span: specifier.span,
                node: specifier.node_id(),
                text: self.export_name(&specifier.local),
                alias: is_renamed.then(|| self.export_name(&specifier.exported)),
                is_type: specifier.export_kind.is_type(),
                is_export: true,
            }
        });
        let names = names.collect();
        self.check_names(names);
    }

    /// What holds the statement, if the node is a statement of its own.
    fn block_of_statement(&self, node: NodeId) -> Option<NodeId> {
        let mut parents = self
            .ctx()
            .nodes()
            .ancestors(node)
            .filter(|parent| !matches!(parent.kind(), AstKind::ParenthesizedExpression(_)));
        let is_statement = matches!(parents.next()?.kind(), AstKind::ExpressionStatement(_));
        parents.next().filter(|_| is_statement).map(oxc_semantic::AstNode::id)
    }

    fn visit_assignment(&mut self, assignment: &AssignmentExpression<'a>, node: NodeId) {
        let Some(block) = self.block_of_statement(node) else { return };
        let left = &assignment.left;
        let is_exports = if let Some(member) = left.as_member_expression() {
            is_module_exports(member, self.ctx())
        } else if let oxc_ast::ast::AssignmentTarget::AssignmentTargetIdentifier(name) = left {
            name.name == "exports" && {
                let manager = self.ctx().scope_manager();
                let scope = &manager.scopes[manager.scope_of(node, self.ctx())];
                !scope.variables.iter().any(|it| manager.variables[*it].name == "exports")
            }
        } else {
            return;
        };
        if !is_exports {
            let Some(member) = left.as_member_expression() else { return };
            let Some(names) = named_cjs_export(member, self.ctx()) else { return };
            if names.is_empty() {
                return;
            }
            let name = names.join(".");
            let (root_id, root) = self.root_of(node);
            let entry = Entry {
                span: assignment.span,
                root,
                root_id,
                value: name.clone(),
                display_name: name,
                alias: None,
                kind: EntryKind::Export,
                import_kind: ModuleKind::Unknown,
                is_type_export: false,
                rank: 0.0,
                is_multiline: false,
                is_unassigned: false,
            };
            add_to_block(&mut self.exports, block, entry);
            return;
        }
        let Expression::ObjectExpression(object) = assignment.right.without_parentheses() else {
            return;
        };
        let names = object.properties.iter().map(|property| {
            let ObjectPropertyKind::ObjectProperty(property) = property else { return None };
            let Expression::Identifier(value) = property.value.without_parentheses() else {
                return None;
            };
            let (name, key) = key_identifier(&property.key)?;
            Some(Name {
                span: property.span,
                node: property.node_id(),
                text: name.to_string(),
                alias: (key.start != value.span.start).then(|| value.name.to_string()),
                is_type: false,
                is_export: true,
            })
        });
        if let Some(names) = names.collect() {
            self.check_names(names);
        }
    }

    /// Checks the order of the names in one pair of braces.
    fn check_names(&self, names: Vec<Name>) {
        if names.len() < 2 {
            return;
        }
        let entries = names.into_iter().map(|name| Entry {
            span: name.span,
            root: name.span,
            root_id: name.node,
            value: format!("{}:{}", name.text, name.alias.as_deref().unwrap_or_default()),
            display_name: name.text,
            alias: name.alias,
            kind: if name.is_export { EntryKind::Export } else { EntryKind::Import },
            // An `export` specifier has `exportKind` in place of `importKind`
            import_kind: if name.is_export {
                ModuleKind::Unknown
            } else {
                self.module_kind(name.is_type)
            },
            is_type_export: name.is_export && name.is_type,
            rank: match self.named.types {
                NamedTypes::Mixed => 0.0,
                NamedTypes::TypesFirst => f64::from(u8::from(!name.is_type)),
                NamedTypes::TypesLast => f64::from(u8::from(name.is_type)),
            },
            is_multiline: false,
            is_unassigned: false,
        });
        let mut entries: Vec<Entry> = entries.collect();
        if self.alphabetize.order != SortOrder::Ignore {
            rank_by_name(&mut entries, self.alphabetize, self.reporter.original);
        }
        self.reporter.check_order(&entries, Category::Named);
    }

    /// Checks each block once all of its imports are known.
    fn finish(mut self) {
        let config = &self.rule.config;
        let between = config.newlines_between.mode();
        let between_types = config.newlines_between_types.map_or(between, NewlinesOption::mode);
        let has_islands = [between, between_types].contains(&Newlines::AlwaysAndInsideGroups);
        let goes_first = self.wants_unassigned_first();
        let newlines = NewlineOptions {
            between,
            between_types,
            distinct_group: config.distinct_group.unwrap_or(true),
            sorts_types: self.sorts_types,
            consolidates_islands: config.consolidate_islands == Islands::InsideGroups
                && has_islands,
            keeps_unassigned: goes_first,
        };
        for (_, entries) in &mut self.found {
            if between != Newlines::Ignore || between_types != Newlines::Ignore {
                self.reporter.check_newlines(entries, newlines);
            }
            if self.alphabetize.order != SortOrder::Ignore {
                rank_selected_by_name(
                    entries,
                    |entry| !(goes_first && entry.is_unassigned),
                    self.alphabetize,
                    self.reporter.original,
                );
            }
            self.reporter.check_order(entries, Category::Import);
        }
        if self.alphabetize.order == SortOrder::Ignore {
            return;
        }
        for (_, entries) in &mut self.exports {
            rank_by_name(entries, self.alphabetize, self.reporter.original);
            self.reporter.check_order(entries, Category::Exports);
        }
    }
}

/// One name in braces.
struct Name {
    span: Span,
    node: NodeId,
    text: String,
    /// The name after `as`, or the variable that gets the property.
    alias: Option<String>,
    is_type: bool,
    is_export: bool,
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<Order>();
}
