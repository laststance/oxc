//! `lib/utils/hook-ownership.js`, finds out which component each custom Hook of a project belongs to.
//!
//! It follows every call through imports, exports and aliases. As soon as a use is not clear, the
//! Hook gets a reason, and nobody claims to know its owner.

use std::rc::Rc;

use cow_utils::CowUtils;
use lazy_regex::{Lazy, Regex, lazy_regex};
use rustc_hash::{FxHashMap, FxHashSet};

use oxc_span::Span;
use oxc_type_aware::{
    TypeServices,
    ast::{self, Kind, Node, NodeFlags, SourceFile, Symbol, SymbolFlags},
    core::{Context, P, tspath},
    scanner, start_of,
};

use crate::eslint_parity::utils::{
    js_text::from_typescript,
    laststance_react_next::{is_custom_hook_name, is_pascal_case},
};

static VERIFICATION_FILE: Lazy<Regex> = lazy_regex!(
    r"(?:^|/)(?:__tests__|__mocks__|\.storybook)(?:/|$)|\.(?:test|spec|stories|story)\.[cm]?[jt]sx?$"
);
static GENERATED_FILE: Lazy<Regex> = lazy_regex!(
    r"(?:^|/)(?:__generated__|generated|\.next)(?:/|$)|\.(?:generated|gen)\.[cm]?[jt]sx?$"
);
static ASSET_IMPORT: Lazy<Regex> = lazy_regex!(
    r"\.(?:css|s[ac]ss|less|styl|svg|png|jpe?g|gif|webp|avif|ico|json|woff2?|ttf|otf|eot)(?:[?#].*)?$"
);
static REACT_PACKAGE: Lazy<Regex> = lazy_regex!(r"/node_modules/(?:@types/)?react/");

/// A Hook that the rule reports, at its name.
pub struct Finding {
    pub span: Span,
    pub message: String,
}

/// The result for a whole project.
pub struct HookOwnership {
    /// Real path of each file, since a link gives one file several names.
    real_paths: FxHashMap<String, String>,
    findings: FxHashMap<String, Vec<Finding>>,
}

impl HookOwnership {
    /// Builds the result, or says why the project does not allow one.
    pub fn new(types: &TypeServices) -> Result<Self, String> {
        let mut analysis = Analysis::new(types)?;
        analysis.run()?;
        Ok(analysis.finish())
    }

    /// Hooks that the file defines and the rule reports.
    pub fn findings_of(&self, file: P<SourceFile>) -> &[Finding] {
        self.real_paths
            .get(file.file_name())
            .and_then(|path| self.findings.get(path))
            .map_or(&[], Vec::as_slice)
    }
}

/// `package.json` with the folder it is in.
struct Package {
    directory: String,
    data: serde_json::Value,
}

struct FileInfo {
    path: String,
    /// Whether the file belongs to another package.
    is_external: bool,
    /// Whether it is a test or a story.
    is_verification: bool,
    is_generated: bool,
    /// Whether other projects can import from its package.
    is_public: bool,
}

/// A function with a body.
struct Record {
    node: P<Node>,
    source: P<SourceFile>,
    file: String,
    name: String,
    is_hook: bool,
    is_component: bool,
    /// Whether the rule can ask to move it.
    is_target: bool,
    is_opaque: bool,
    /// Hooks that it calls.
    edges: Vec<usize>,
    /// Components that use it. Two are enough to know that it is shared.
    owners: Vec<usize>,
    /// Why nobody can tell who uses it.
    reason: Option<String>,
}

type Nodes = FxHashSet<P<Node>>;
/// Names of each module that a search already followed.
type SeenExports = FxHashMap<P<Symbol>, FxHashSet<&'static str>>;

/// Names of everything in the project that can stand for a function, a module or a wrapper of React.
///
/// [`Analysis::symbol_at`] asks it. The type of `a` in `a.b` can take long to work out. The symbol of `a.b` comes from
/// a declaration with the name `b`, so if no such declaration leads anywhere, nobody needs that type.
struct Names(FxHashSet<&'static str>);

impl Names {
    fn new(types: &TypeServices) -> Self {
        // `memo` and `forwardRef` count wherever they come from, and `default` can be the name of anything
        let mut names = Self(FxHashSet::from_iter(["default", "forwardRef", "memo"]));
        let mut by_value = FxHashMap::default();
        for source in types.program.get_source_files() {
            if source.is_declaration_file() {
                names.add_renamed(source.statements.nodes());
            } else {
                names.add_declarations(source.as_node(), types, &mut by_value);
            }
        }
        // `{ load: useCart }` makes `load` a name to follow, and `{ start: api.load }` then `start`
        let mut pending: Vec<&'static str> = names.0.iter().copied().collect();
        while let Some(name) = pending.pop() {
            for name in by_value.remove(name).into_iter().flatten() {
                if names.0.insert(name) {
                    pending.push(name);
                }
            }
        }
        names
    }

    /// Adds what a file without code calls by another name, as in `export { memo as wrap }`. Such a file can also pass
    /// on a function of the project under its own name, which `add_declarations` finds.
    fn add_renamed(&mut self, statements: &[P<Node>]) {
        for statement in statements {
            if statement.kind() == Kind::ModuleDeclaration {
                self.add_renamed(statements_of(*statement));
            }
            self.add_renamed_in(*statement);
        }
    }

    fn add_renamed_in(&mut self, node: P<Node>) {
        let is_same_name =
            ast::is_import_or_export_specifier(node) && node.property_name().is_none();
        if let Some(symbol) = node.symbol().filter(|symbol| !is_same_name && leads_on(*symbol)) {
            self.0.insert(symbol.name());
        }
        if matches!(
            node.kind(),
            Kind::ImportDeclaration
                | Kind::ImportClause
                | Kind::NamedImports
                | Kind::ExportDeclaration
                | Kind::NamedExports
        ) {
            for_each_child(node, |child| self.add_renamed_in(child));
        }
    }

    /// @param `by_value` - Gets the names whose value is another name, by that name.
    fn add_declarations(
        &mut self,
        node: P<Node>,
        types: &TypeServices,
        by_value: &mut FxHashMap<&'static str, Vec<&'static str>>,
    ) {
        if let Some(symbol) = node.symbol() {
            // The checker knows the name of `[KEY]: useCart`
            let name = || {
                let symbol = types.checker().get_symbol_of_declaration_exported(node);
                symbol.map_or("", |symbol| symbol.name())
            };
            if leads_on(symbol) || is_function(node) {
                self.0.insert(name());
            } else if let Some(value) = initializer_of(node).map(unwrap) {
                let value = match value.kind() {
                    Kind::CallExpression => value.expression().map_or(value, unwrap),
                    _ => value,
                };
                match value.kind() {
                    Kind::Identifier | Kind::PropertyAccessExpression => {
                        let value = name_node(value).text();
                        by_value.entry(value).or_default().push(name());
                    }
                    // Both can stand for a function
                    Kind::ThisKeyword | Kind::MetaProperty => {
                        self.0.insert(name());
                    }
                    _ if is_function(value) => {
                        self.0.insert(name());
                    }
                    _ => {}
                }
            }
        }
        for_each_child(node, |child| self.add_declarations(child, types, by_value));
    }
}

/// Whether the symbol is a module, or another name of something.
fn leads_on(symbol: P<Symbol>) -> bool {
    is_module(symbol) || symbol.flags().intersects(SymbolFlags::Alias)
}

fn is_function(node: P<Node>) -> bool {
    ast::is_function_like(node) && node.body().is_some()
}

struct Analysis<'c> {
    types: &'c TypeServices,
    names: Names,
    root: String,
    /// Starts of the import paths that `paths` in `tsconfig.json` maps to files of the project.
    local_prefixes: Vec<String>,
    sources: Vec<P<SourceFile>>,
    files: FxHashMap<P<SourceFile>, Rc<FileInfo>>,
    packages: FxHashMap<String, Option<Rc<Package>>>,
    imported_verification: FxHashSet<P<SourceFile>>,
    records: Vec<Record>,
    record_of: FxHashMap<P<Node>, usize>,
    record_at: FxHashMap<(String, u32, Kind), usize>,
    /// Variables and properties that some code writes to.
    assigned: FxHashSet<P<Symbol>>,
}

const ESCAPED_NAMESPACE: &str = "a dynamic or escaped namespace may consume this Hook";

/// `unwrap`, removes parentheses and types around a value.
fn unwrap(mut node: P<Node>) -> P<Node> {
    while is_wrapper(node)
        && let Some(inner) = node.expression()
    {
        node = inner;
    }
    node
}

fn is_wrapper(node: P<Node>) -> bool {
    matches!(
        node.kind(),
        Kind::ParenthesizedExpression
            | Kind::AsExpression
            | Kind::TypeAssertionExpression
            | Kind::NonNullExpression
            | Kind::SatisfiesExpression
            | Kind::ExpressionWithTypeArguments
    )
}

/// `declaration.initializer`, which most kinds of nodes do not have.
fn initializer_of(node: P<Node>) -> Option<P<Node>> {
    matches!(
        node.kind(),
        Kind::VariableDeclaration
            | Kind::Parameter
            | Kind::BindingElement
            | Kind::PropertyDeclaration
            | Kind::PropertySignature
            | Kind::PropertyAssignment
            | Kind::EnumMember
            | Kind::JsxAttribute
    )
    .then(|| node.initializer())
    .flatten()
}

fn is_const_variable(node: P<Node>) -> bool {
    node.kind() == Kind::VariableDeclaration
        && node.parent().is_some_and(|list| list.flags().intersects(NodeFlags::Const))
}

fn is_property_access(node: P<Node>) -> bool {
    node.kind() == Kind::PropertyAccessExpression
}

fn is_element_access(node: P<Node>) -> bool {
    node.kind() == Kind::ElementAccessExpression
}

/// Whether the key in `object[key]` is not written down as a text.
fn has_dynamic_key(node: P<Node>) -> bool {
    is_element_access(node)
        && !ast::is_string_literal_like(node.as_element_access_expression().argument_expression)
}

/// The node whose symbol a value has: the name behind the dot of `a.b`.
fn name_node(node: P<Node>) -> P<Node> {
    if is_property_access(node) { node.name().unwrap_or(node) } else { node }
}

fn is_module(symbol: P<Symbol>) -> bool {
    symbol.flags().intersects(SymbolFlags::Module)
}

fn for_each_child(node: P<Node>, mut visit: impl FnMut(P<Node>)) {
    node.for_each_child(&mut |child| {
        visit(child);
        false
    });
}

fn is_type_only_clause(clause: P<Node>) -> bool {
    clause.as_import_clause().phase_modifier.get() == Kind::TypeKeyword
}

fn add<T: PartialEq>(list: &mut Vec<T>, value: T) {
    if !list.contains(&value) {
        list.push(value);
    }
}

fn relative_path(root: &str, file: &str) -> String {
    let options = tspath::ComparePathsOptions {
        use_case_sensitive_file_names: true,
        current_directory: root.to_string(),
    };
    tspath::get_relative_path_from_directory(root, file, &options)
}

fn is_within(directory: &str, file: &str) -> bool {
    file.strip_prefix(directory)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/') || directory.ends_with('/'))
}

/// Whether a value of `package.json` counts as true in JavaScript.
fn is_truthy(value: Option<&serde_json::Value>) -> bool {
    match value {
        None | Some(serde_json::Value::Null) => false,
        Some(serde_json::Value::Bool(value)) => *value,
        Some(serde_json::Value::String(text)) => !text.is_empty(),
        Some(serde_json::Value::Number(number)) => number.as_f64() != Some(0.0),
        Some(_) => true,
    }
}

impl<'c> Analysis<'c> {
    fn new(types: &'c TypeServices) -> Result<Self, String> {
        let options = types.program.options();
        if options.config_file_path.is_empty()
            || !types.program.command_line().project_references().is_empty()
        {
            return Err("no-single-use-hook-file requires one complete application Program with a configured tsconfig.json and no project references; include every production consumer in that project.".to_string());
        }
        let fs = types.program.host().fs();
        let root = fs.realpath(&tspath::get_directory_path(&options.config_file_path));
        // `*` alone does not make every package a part of the project
        let local_prefixes =
            options.paths.iter().flat_map(|paths| paths.keys()).filter_map(|key| {
                let prefix = key.split('*').next().unwrap_or_default();
                (!prefix.is_empty()).then(|| prefix.to_string())
            });
        Ok(Self {
            types,
            names: Names::new(types),
            local_prefixes: local_prefixes.collect(),
            root,
            sources: types
                .program
                .get_source_files()
                .iter()
                .copied()
                .filter(|source| !source.is_declaration_file())
                .collect(),
            files: FxHashMap::default(),
            packages: FxHashMap::default(),
            imported_verification: FxHashSet::default(),
            records: vec![],
            record_of: FxHashMap::default(),
            record_at: FxHashMap::default(),
            assigned: FxHashSet::default(),
        })
    }

    /// `packageAt`, the closest `package.json` at or above a folder.
    fn package_at(&mut self, directory: &str) -> Result<Option<Rc<Package>>, String> {
        if let Some(package) = self.packages.get(directory) {
            return Ok(package.clone());
        }
        let file = tspath::combine_paths(directory, &["package.json"]);
        let fs = self.types.program.host().fs();
        let package = if fs.file_exists(&file) {
            let data = fs.read_file(&file).and_then(|text| serde_json::from_str(&text).ok());
            let Some(data) = data else {
                return Err(format!(
                    "no-single-use-hook-file cannot read package boundary {file}."
                ));
            };
            Some(Rc::new(Package { directory: directory.to_string(), data }))
        } else {
            let parent = tspath::get_directory_path(directory);
            if parent == directory { None } else { self.package_at(&parent)? }
        };
        self.packages.insert(directory.to_string(), package.clone());
        Ok(package)
    }

    fn file_info(&mut self, source: P<SourceFile>) -> Result<Rc<FileInfo>, String> {
        if let Some(info) = self.files.get(&source) {
            return Ok(Rc::clone(info));
        }
        let path = self.types.program.host().fs().realpath(source.file_name());
        let package = self.package_at(&tspath::get_directory_path(&path))?;
        let root = self.root.clone();
        let application = self.package_at(&root)?;
        let directory_of =
            |package: &Option<Rc<Package>>| package.as_ref().map(|it| it.directory.clone());
        let start: String = source.text().chars().take(300).collect();
        let start = start.cow_to_ascii_lowercase();
        let info = Rc::new(FileInfo {
            is_external: !is_within(&root, &path)
                || path.contains("/node_modules/")
                || directory_of(&package) != directory_of(&application),
            is_verification: VERIFICATION_FILE.is_match(&path),
            is_generated: GENERATED_FILE.is_match(&path)
                || start.contains("@generated")
                || start.contains("auto-generated"),
            is_public: package.is_some_and(|package| {
                package.data.get("private") != Some(&serde_json::Value::Bool(true))
                    && ["exports", "main", "module"]
                        .iter()
                        .any(|key| is_truthy(package.data.get(key)))
            }),
            path,
        });
        self.files.insert(source, Rc::clone(&info));
        Ok(info)
    }

    /// [`Self::file_info`] for a file that `run` already looked at.
    fn known_info(&self, source: P<SourceFile>) -> Rc<FileInfo> {
        Rc::clone(&self.files[&source])
    }

    fn run(&mut self) -> Result<(), String> {
        for file in self.types.program.command_line().file_names() {
            if self.types.program.get_source_file(file).is_none() {
                return Err(format!(
                    "no-single-use-hook-file cannot analyze missing project source {file}."
                ));
            }
        }
        // An error in the syntax can hide a use of a Hook
        for source in self.sources.clone() {
            if !self.file_info(source)?.is_verification {
                self.assert_parseable(source)?;
            }
        }
        let active = self.active_sources()?;
        for source in &active {
            if self.known_info(*source).is_verification {
                self.assert_parseable(*source)?;
            }
            self.scan_assignments(source.as_node());
        }
        for source in &active {
            self.index_functions(source.as_node(), *source, None)?;
        }
        for source in &active {
            self.seed_bindings(source.as_node());
        }
        for source in &active {
            let info = self.known_info(*source);
            if info.is_external || info.is_public {
                let module = self.module_of(*source);
                self.protect_namespace(
                    module,
                    source.as_node(),
                    &mut FxHashSet::default(),
                    "an exposed package export may have consumers outside this application",
                );
            }
        }
        self.seed_owners();
        for source in &active {
            self.scan_uses(source.as_node(), None);
        }
        self.propagate();
        Ok(())
    }

    fn assert_parseable(&self, source: P<SourceFile>) -> Result<(), String> {
        let errors =
            self.types.program.get_syntactic_diagnostics(&Context::default(), Some(source));
        if errors.is_empty() {
            return Ok(());
        }
        Err(format!(
            "no-single-use-hook-file cannot analyze unparseable source {}; fix parser errors before linting.",
            source.file_name()
        ))
    }

    /// Files that run in production, and the tests that such a file imports.
    fn active_sources(&mut self) -> Result<Vec<P<SourceFile>>, String> {
        let mut dependencies: FxHashMap<P<SourceFile>, Vec<P<SourceFile>>> = FxHashMap::default();
        for source in self.sources.clone() {
            let mut imports = vec![];
            for statement in source.statements.nodes() {
                let Some(specifier) = runtime_module_specifier(*statement) else { continue };
                let module = self.symbol_at(specifier);
                let dependency = module.and_then(|module| {
                    let file =
                        module.declarations().iter().find(|it| it.kind() == Kind::SourceFile);
                    file.and_then(|file| ast::get_source_file_of_node(*file))
                });
                let text = specifier.text();
                let is_project_file = |dependency: P<SourceFile>| {
                    is_within(
                        &self.root,
                        &self.types.program.host().fs().realpath(dependency.file_name()),
                    ) && !dependency.file_name().contains("node_modules")
                };
                if dependency.is_none_or(|it| it.is_declaration_file())
                    && self.is_local(text)
                    && !ASSET_IMPORT.is_match(text)
                    && !self.known_info(source).is_verification
                    && dependency.is_none_or(is_project_file)
                {
                    return Err(format!(
                        "no-single-use-hook-file needs complete runtime source for {} imported by {}; fix the typed project before linting.",
                        from_typescript(text),
                        source.file_name()
                    ));
                }
                imports.extend(dependency.filter(|it| !it.is_declaration_file()));
            }
            dependencies.insert(source, imports);
        }
        let mut queue = vec![];
        for source in self.sources.clone() {
            if !self.known_info(source).is_verification {
                queue.push(source);
            }
        }
        let mut visited: FxHashSet<P<SourceFile>> = queue.iter().copied().collect();
        let mut index = 0;
        while index < queue.len() {
            for dependency in dependencies.get(&queue[index]).into_iter().flatten() {
                if self.file_info(*dependency)?.is_verification {
                    self.imported_verification.insert(*dependency);
                }
                if visited.insert(*dependency) {
                    queue.push(*dependency);
                }
            }
            index += 1;
        }
        let sources = self.sources.iter().copied().filter(|source| {
            !self.known_info(*source).is_verification || self.imported_verification.contains(source)
        });
        Ok(sources.collect())
    }

    fn is_local(&self, specifier: &str) -> bool {
        specifier.starts_with('.')
            || self.local_prefixes.iter().any(|prefix| specifier.starts_with(prefix))
    }

    /// `symbolAt`, what a name stands for behind all imports.
    fn symbol_at(&self, node: P<Node>) -> Option<P<Symbol>> {
        let parent = node.parent();
        let access = if is_property_access(node) { Some(node) } else { parent };
        if let Some(name) = access.filter(|it| is_property_access(*it)).and_then(|it| it.name())
            && (is_property_access(node) || node == name)
            && !self.names.0.contains(name.text())
        {
            return None;
        }
        let mut checker = self.types.checker();
        let mut symbol = match parent {
            Some(parent)
                if node.kind() == Kind::Identifier
                    && parent.kind() == Kind::ShorthandPropertyAssignment =>
            {
                checker.get_shorthand_assignment_value_symbol(Some(parent))
            }
            _ => checker.get_symbol_at_location_exported(node),
        }?;
        let mut seen = vec![];
        while symbol.flags().intersects(SymbolFlags::Alias) {
            // An import of itself stands for nothing
            if seen.contains(&symbol) {
                return None;
            }
            seen.push(symbol);
            symbol = checker.get_aliased_symbol(symbol);
        }
        Some(symbol)
    }

    /// `checker.getSymbolAtLocation(source)`. Version 7 of TypeScript also answers for a CommonJS file.
    fn module_of(&self, file: P<SourceFile>) -> Option<P<Symbol>> {
        file.external_module_indicator()?;
        self.types.checker().get_symbol_at_location_exported(file.as_node())
    }

    fn is_assigned(&self, symbol: Option<P<Symbol>>) -> bool {
        symbol.is_some_and(|symbol| self.assigned.contains(&symbol))
    }

    /// Whether the callee is `memo` or `forwardRef` of React.
    fn is_react_wrapper(&self, expression: P<Node>, seen: &mut Nodes) -> bool {
        let node = unwrap(expression);
        if !seen.insert(node) {
            return false;
        }
        let Some(symbol) = self.symbol_at(name_node(node)) else { return false };
        if self.assigned.contains(&symbol) {
            return false;
        }
        symbol.declarations().iter().any(|declaration| {
            if is_const_variable(*declaration)
                && let Some(value) = initializer_of(*declaration)
                && self.is_react_wrapper(value, seen)
            {
                return true;
            }
            if !matches!(symbol.name(), "memo" | "forwardRef") {
                return false;
            }
            let is_in_react = ast::get_source_file_of_node(*declaration).is_some_and(|file| {
                let path = self.types.program.host().fs().realpath(file.file_name());
                REACT_PACKAGE.is_match(&path)
            });
            is_in_react || {
                // `declare module 'react'`
                let mut parent = declaration.parent();
                loop {
                    let Some(node) = parent else { break false };
                    if node.kind() == Kind::ModuleDeclaration
                        && node.name().is_some_and(|name| {
                            name.kind() == Kind::StringLiteral && name.text() == "react"
                        })
                    {
                        break true;
                    }
                    parent = node.parent();
                }
            }
        })
    }

    /// `resolveFunction`, the function that a value stands for.
    ///
    /// @param `is_static` - Whether to give up if some code can change the value.
    fn resolve_function(
        &self,
        expression: Option<P<Node>>,
        seen: &mut Nodes,
        is_static: bool,
    ) -> Option<usize> {
        let node = unwrap(expression?);
        if !seen.insert(node) {
            return None;
        }
        if let Some(record) = self.record_of.get(&node) {
            return Some(*record);
        }
        if node.kind() == Kind::CallExpression {
            return if self.is_react_wrapper(node.expression()?, &mut Nodes::default()) {
                self.resolve_function(node.arguments().first().copied(), seen, is_static)
            } else {
                None
            };
        }
        if has_dynamic_key(node) {
            return None;
        }
        if is_static
            && (is_property_access(node) || is_element_access(node))
            && self.namespace_symbol(node.expression(), &mut Nodes::default(), true).is_none()
        {
            return None;
        }
        let symbol = self.symbol_at(name_node(node));
        if is_static && self.is_assigned(symbol) {
            return None;
        }
        for declaration in symbol?.declarations() {
            if is_static
                && declaration.kind() == Kind::VariableDeclaration
                && !is_const_variable(*declaration)
            {
                return None;
            }
            if let Some(record) = self.record_of.get(declaration) {
                return Some(*record);
            }
            let value = if declaration.kind() == Kind::ExportAssignment {
                declaration.expression()
            } else {
                initializer_of(*declaration)
            };
            if let Some(record) = self.resolve_function(value, seen, is_static) {
                return Some(record);
            }
        }
        None
    }

    /// [`Self::resolve_function`] from the start.
    fn function_of(&self, expression: P<Node>) -> Option<usize> {
        self.resolve_function(Some(expression), &mut Nodes::default(), false)
    }

    /// `namespaceSymbol`, the module that a value holds, as after `import * as hooks`.
    fn namespace_symbol(
        &self,
        expression: Option<P<Node>>,
        seen: &mut Nodes,
        is_static: bool,
    ) -> Option<P<Symbol>> {
        let node = unwrap(expression?);
        if !seen.insert(node) {
            return None;
        }
        if is_static
            && (is_property_access(node) || is_element_access(node))
            && self.namespace_symbol(node.expression(), seen, true).is_none()
        {
            return None;
        }
        let symbol = self.symbol_at(node)?;
        if is_static && self.is_assigned(Some(symbol)) {
            return None;
        }
        if is_module(symbol) {
            return Some(symbol);
        }
        symbol.declarations().iter().find_map(|declaration| {
            if is_static && !is_const_variable(*declaration) {
                return None;
            }
            self.namespace_symbol(initializer_of(*declaration), seen, is_static)
        })
    }

    fn namespace_of(&self, expression: P<Node>) -> Option<P<Symbol>> {
        self.namespace_symbol(Some(expression), &mut Nodes::default(), false)
    }

    fn scan_assignments(&mut self, node: P<Node>) {
        if node.kind() == Kind::BinaryExpression {
            let assignment = node.as_binary_expression();
            if ast::is_assignment_operator(assignment.operator_token.kind()) {
                self.record_write(assignment.left);
            }
        }
        for_each_child(node, |child| self.scan_assignments(child));
    }

    fn record_write(&mut self, target: P<Node>) {
        if target.kind() == Kind::Identifier || is_property_access(target) {
            let symbol = self.symbol_at(target);
            self.assigned.extend(symbol);
        } else {
            for_each_child(target, |child| self.record_write(child));
        }
    }

    /// `indexFunctions`, writes down every function before anything looks for uses.
    fn index_functions(
        &mut self,
        node: P<Node>,
        source: P<SourceFile>,
        enclosing: Option<usize>,
    ) -> Result<(), String> {
        let mut current = enclosing;
        if is_function(node) {
            let info = self.known_info(source);
            let start = start_of(source, node);
            let identity = (info.path.clone(), start, node.kind());
            // A link can bring the same file into the project twice
            let record = if let Some(existing) = self.record_at.get(&identity) {
                if self.records[*existing].source.text() != source.text() {
                    return Err(format!(
                        "no-single-use-hook-file found conflicting compiler snapshots for {}; rebuild the complete typed project.",
                        info.path
                    ));
                }
                *existing
            } else {
                let (name, is_opaque, is_wrapped) = self.binding_for(node);
                self.records.push(Record {
                    node,
                    source,
                    file: info.path.clone(),
                    is_hook: is_custom_hook_name(&name),
                    is_component: is_wrapped || is_pascal_case(&name) || returns_jsx(node),
                    name: if name.is_empty() { "default".to_string() } else { name },
                    is_target: enclosing.is_none()
                        && !info.is_external
                        && !info.is_verification
                        && !info.is_generated,
                    is_opaque,
                    edges: vec![],
                    owners: vec![],
                    reason: None,
                });
                self.record_at.insert(identity, self.records.len() - 1);
                self.records.len() - 1
            };
            self.record_of.insert(node, record);
            current = Some(record);
        }
        let mut result = Ok(());
        for_each_child(node, |child| {
            if result.is_ok() {
                result = self.index_functions(child, source, current);
            }
        });
        result
    }

    /// `bindingFor`, the name of a function, whether an unknown call wraps it, and whether React does.
    fn binding_for(&self, node: P<Node>) -> (String, bool, bool) {
        let text_of = |name: Option<P<Node>>| {
            name.filter(|name| name.kind() == Kind::Identifier).map(|name| name.text().to_string())
        };
        let mut name = text_of(node.name()).unwrap_or_default();
        let (mut is_opaque, mut is_wrapped) = (false, false);
        let mut ancestor = node.parent();
        while let Some(current) = ancestor
            && !ast::is_function_like(current)
            && current.kind() != Kind::SourceFile
        {
            if current.kind() == Kind::CallExpression
                && let Some(callee) = current.expression()
            {
                let is_known = self.is_react_wrapper(callee, &mut Nodes::default());
                is_wrapped |= is_known;
                is_opaque |= !is_known;
            }
            if current.kind() == Kind::VariableDeclaration {
                if let Some(variable) = text_of(current.name()) {
                    name = variable;
                }
                break;
            }
            ancestor = current.parent();
        }
        (name, is_opaque, is_wrapped)
    }

    /// `seedBindings`, takes a function for a Hook if some other name of it is one.
    fn seed_bindings(&mut self, node: P<Node>) {
        if node.kind() == Kind::Identifier
            && is_custom_hook_name(node.text())
            && let Some(record) = self.function_of(node)
        {
            let record = &mut self.records[record];
            if !record.is_hook {
                record.name = node.text().to_string();
            }
            record.is_hook = true;
        }
        for_each_child(node, |child| self.seed_bindings(child));
    }

    /// `reasonAt`, the reason with the place in the code.
    fn reason_at(&self, node: P<Node>, reason: &str) -> String {
        let Some(source) = ast::get_source_file_of_node(node) else { return reason.to_string() };
        let line = scanner::get_ecma_line_of_position(source.get(), start_of(source, node)) + 1;
        let path = relative_path(&self.root, &self.known_info(source).path);
        format!("{reason} at {path}:{line}")
    }

    fn set_reason(&mut self, record: usize, node: P<Node>, reason: &str) {
        if self.records[record].reason.is_none() {
            self.records[record].reason = Some(self.reason_at(node, reason));
        }
    }

    /// `isTransport`, whether the code only passes the value on, as an import or a call does.
    fn is_transport(&self, node: P<Node>) -> bool {
        let mut current = node;
        // The name behind a dot belongs to the whole access
        if node.kind() == Kind::Identifier
            && node.parent().is_some_and(|it| is_property_access(it) && it.name() == Some(node))
        {
            return true;
        }
        while let Some(parent) = current.parent() {
            let is_access = is_property_access(parent) || is_element_access(parent);
            let is_inner = (is_access
                || is_wrapper(parent)
                || matches!(parent.kind(), Kind::CallExpression | Kind::ExportAssignment))
                && parent.expression() == Some(current);
            if is_access && is_inner && self.namespace_of(current).is_some() {
                return true;
            }
            if is_inner && is_wrapper(parent) {
                current = parent;
                continue;
            }
            let kind = parent.kind();
            if ast::is_type_node(parent)
                || matches!(kind, Kind::ImportDeclaration | Kind::ExportDeclaration)
                || (kind == Kind::VariableDeclaration || ast::is_function_like(parent))
                    && parent.name() == Some(current)
                || matches!(kind, Kind::CallExpression | Kind::ExportAssignment) && is_inner
            {
                return true;
            }
            if kind == Kind::VariableDeclaration
                && initializer_of(parent) == Some(current)
                && parent.name().is_some_and(|name| name.kind() == Kind::Identifier)
            {
                return is_const_variable(parent);
            }
            if ast::is_expression(parent) || ast::is_statement(parent) {
                return false;
            }
            current = parent;
        }
        false
    }

    /// `runtimeBindingTargets`, the values behind a name, without types.
    fn runtime_binding_targets(
        &self,
        local: Option<P<Symbol>>,
        seen: &mut SeenExports,
    ) -> Vec<P<Symbol>> {
        let mut targets = vec![];
        let Some(local) = local else { return targets };
        for binding in local.declarations() {
            let (clause, name, is_type_only) = match binding.kind() {
                Kind::ImportClause => (Some(*binding), Some("default"), false),
                Kind::ImportSpecifier => {
                    let specifier = binding.as_import_specifier();
                    let name = specifier.property_name().unwrap_or_else(|| specifier.name());
                    let clause = binding.parent().and_then(|bindings| bindings.parent());
                    (clause, Some(name.text()), specifier.is_type_only())
                }
                Kind::NamespaceImport => (binding.parent(), None, false),
                _ => {
                    if local.flags().intersects(SymbolFlags::Value) {
                        add(&mut targets, local);
                    }
                    continue;
                }
            };
            let Some(clause) = clause.filter(|it| !is_type_only && !is_type_only_clause(*it))
            else {
                continue;
            };
            let Some(name) = name else {
                let module = self.types.checker().get_aliased_symbol(local);
                add(&mut targets, module);
                continue;
            };
            let specifier = clause.parent().map(|it| it.as_import_declaration().module_specifier);
            let module = specifier.and_then(|specifier| self.symbol_at(specifier));
            for target in self.runtime_export_targets(module, name, seen) {
                add(&mut targets, target);
            }
        }
        targets
    }

    /// `runtimeExportTargets`, the values that a module exports under a name.
    fn runtime_export_targets(
        &self,
        module: Option<P<Symbol>>,
        name: &'static str,
        seen: &mut SeenExports,
    ) -> Vec<P<Symbol>> {
        let mut targets = vec![];
        let Some(module) = module else { return targets };
        if !seen.entry(module).or_default().insert(name) {
            return targets;
        }
        let direct = module.exports().and_then(|exports| exports.lookup(name));
        for (direct, declaration) in
            direct.iter().flat_map(|direct| direct.declarations().iter().map(|it| (*direct, *it)))
        {
            let found = match declaration.kind() {
                Kind::ExportSpecifier => {
                    let specifier = declaration.as_export_specifier();
                    let statement = declaration.parent().and_then(|clause| clause.parent());
                    let Some(statement) = statement.map(|it| it.as_export_declaration()) else {
                        continue;
                    };
                    if specifier.is_type_only || statement.is_type_only {
                        continue;
                    }
                    if let Some(source) = statement.module_specifier {
                        let name = specifier.property_name.unwrap_or(specifier.name).text();
                        self.runtime_export_targets(self.symbol_at(source), name, seen)
                    } else {
                        let local = self
                            .types
                            .checker()
                            .get_export_specifier_local_target_symbol(declaration);
                        self.runtime_binding_targets(local, seen)
                    }
                }
                Kind::NamespaceExport => {
                    let is_type_only = declaration
                        .parent()
                        .is_some_and(|statement| statement.as_export_declaration().is_type_only);
                    if is_type_only {
                        continue;
                    }
                    vec![self.types.checker().get_aliased_symbol(direct)]
                }
                _ if direct.flags().intersects(SymbolFlags::Value) => vec![direct],
                Kind::ExportAssignment => {
                    let local = declaration.expression().and_then(|value| {
                        self.types.checker().get_symbol_at_location_exported(unwrap(value))
                    });
                    self.runtime_binding_targets(local, seen)
                }
                _ => continue,
            };
            for target in found {
                add(&mut targets, target);
            }
        }
        // `export *` never passes on the default export, and other exports of the name win
        if !targets.is_empty() || name == "default" {
            return targets;
        }
        for declaration in module.declarations() {
            for statement in statements_of(*declaration) {
                if statement.kind() != Kind::ExportDeclaration {
                    continue;
                }
                let export = statement.as_export_declaration();
                if export.is_type_only || export.export_clause.is_some() {
                    continue;
                }
                let Some(source) = export.module_specifier else { continue };
                for target in self.runtime_export_targets(self.symbol_at(source), name, seen) {
                    add(&mut targets, target);
                }
            }
        }
        targets
    }

    /// `protectNamespace`, gives every Hook of a module a reason, since anything can use it.
    fn protect_namespace(
        &mut self,
        module: Option<P<Symbol>>,
        node: P<Node>,
        seen: &mut FxHashSet<P<Symbol>>,
        reason: &str,
    ) {
        let Some(module) = module.filter(|module| seen.insert(*module)) else { return };
        let exports = self.types.checker().get_exports_of_module_exported(module);
        for exported in exports {
            let targets = self.runtime_export_targets(
                Some(module),
                exported.name(),
                &mut SeenExports::default(),
            );
            for target in targets {
                if is_module(target) {
                    self.protect_namespace(Some(target), node, seen, reason);
                }
                for declaration in target.declarations() {
                    let record = self.record_of.get(declaration).copied().or_else(|| {
                        let value = initializer_of(*declaration).or_else(|| {
                            (declaration.kind() == Kind::ExportAssignment)
                                .then(|| declaration.expression())
                                .flatten()
                        });
                        self.resolve_function(value, &mut Nodes::default(), false)
                    });
                    if let Some(record) = record.filter(|record| self.records[*record].is_hook) {
                        self.set_reason(record, node, reason);
                    }
                }
            }
        }
    }

    /// `protectModuleLoad`, for `import('./file')` and `require('./file')`.
    fn protect_module_load(&mut self, call: P<Node>) {
        let specifier = call.arguments().first().copied();
        let mut module = specifier.and_then(|specifier| self.namespace_of(specifier));
        let mut resolved = None;
        if module.is_none()
            && let Some(specifier) = specifier.filter(|it| ast::is_string_literal_like(*it))
        {
            let text = specifier.text();
            if ASSET_IMPORT.is_match(text) {
                return;
            }
            let file = ast::get_source_file_of_node(call);
            resolved = file.and_then(|file| self.types.resolve_module(text, file.file_name()));
            module = resolved.and_then(|file| self.module_of(file));
            if module.is_none() && !self.is_local(text) {
                return;
            }
        }
        if module.is_some() {
            self.protect_namespace(module, call, &mut FxHashSet::default(), ESCAPED_NAMESPACE);
        }
        for record in 0..self.records.len() {
            if self.records[record].is_hook
                && (module.is_none() || Some(self.records[record].source) == resolved)
            {
                self.set_reason(record, call, "an opaque module load may consume this Hook");
            }
        }
    }

    /// Gives a reason to functions that code outside can use, and makes components their own owner.
    fn seed_owners(&mut self) {
        for record in 0..self.records.len() {
            let Record { node, source, is_opaque, .. } = self.records[record];
            let is_external = self.known_info(source).is_external;
            if is_external || is_opaque || self.imported_verification.contains(&source) {
                let reason = if is_external {
                    "ownership crosses the configured application package boundary"
                } else if is_opaque {
                    "an unrecognized wrapper encloses this implementation"
                } else {
                    "production imports a verification-only module"
                };
                self.set_reason(record, node, reason);
            }
            let it = &mut self.records[record];
            if it.is_component && !it.is_hook && it.reason.is_none() {
                it.owners.push(record);
            }
        }
    }

    /// `scanUses`, writes down which function calls which Hook, and every use that is not clear.
    fn scan_uses(&mut self, node: P<Node>, enclosing: Option<usize>) {
        let current = self.record_of.get(&node).copied().or(enclosing);
        if node.kind() == Kind::CallExpression
            && let Some(callee) = node.expression()
        {
            if callee.kind() == Kind::ImportKeyword
                || callee.kind() == Kind::Identifier && callee.text() == "require"
            {
                self.protect_module_load(node);
            }
            self.scan_call(node, callee, current);
        }
        if has_dynamic_key(node) {
            let namespace = node.expression().and_then(|object| self.namespace_of(object));
            self.protect_namespace(namespace, node, &mut FxHashSet::default(), ESCAPED_NAMESPACE);
        }
        if (node.kind() == Kind::Identifier || is_property_access(node) || is_element_access(node))
            && !self.is_transport(node)
        {
            self.scan_value(node);
        }
        for_each_child(node, |child| self.scan_uses(child, current));
    }

    fn scan_call(&mut self, call: P<Node>, callee: P<Node>, current: Option<usize>) {
        let Some(target) = self.function_of(callee).filter(|it| self.records[*it].is_hook) else {
            return;
        };
        let fixed = self.resolve_function(Some(callee), &mut Nodes::default(), true);
        if fixed != Some(target) {
            self.set_reason(target, call, "a callable binding can be reassigned");
        } else if let Some(current) =
            current.filter(|it| self.records[*it].is_hook || self.records[*it].is_component)
        {
            add(&mut self.records[current].edges, target);
        } else {
            self.set_reason(target, call, "a caller is not a recognized component or Hook");
        }
    }

    /// Looks at a function or module that the code uses as a value.
    fn scan_value(&mut self, node: P<Node>) {
        let Some(record) = self.function_of(node) else {
            let namespace = self.namespace_of(node);
            self.protect_namespace(namespace, node, &mut FxHashSet::default(), ESCAPED_NAMESPACE);
            return;
        };
        if self.records[record].is_hook {
            let reason = "the Hook value escapes a statically resolved call";
            self.set_reason(record, node, reason);
            return;
        }
        if !self.records[record].is_component {
            return;
        }
        let mut argument = node;
        while let Some(parent) = argument.parent().filter(|it| is_wrapper(*it)) {
            argument = parent;
        }
        let is_passed_on = argument.parent().is_some_and(|call| {
            call.kind() == Kind::CallExpression
                && call.arguments().contains(&argument)
                && call
                    .expression()
                    .is_some_and(|callee| !self.is_react_wrapper(callee, &mut Nodes::default()))
        });
        if is_passed_on {
            let reason = "an unrecognized wrapper or callback may change component ownership";
            self.set_reason(record, node, reason);
            self.records[record].owners.retain(|owner| *owner != record);
        }
    }

    /// Passes owners and reasons on from each function to the Hooks that it calls.
    fn propagate(&mut self) {
        let mut queue: Vec<usize> = (0..self.records.len()).collect();
        let mut pending: FxHashSet<usize> = queue.iter().copied().collect();
        let mut index = 0;
        while index < queue.len() {
            let caller = queue[index];
            index += 1;
            pending.remove(&caller);
            for target in self.records[caller].edges.clone() {
                let mut has_changed = false;
                let reason = self.records[caller].reason.clone();
                if reason.is_some() && self.records[target].reason.is_none() {
                    self.records[target].reason = reason;
                    has_changed = true;
                }
                for owner in self.records[caller].owners.clone() {
                    let owners = &mut self.records[target].owners;
                    if owners.len() < 2 && !owners.contains(&owner) {
                        owners.push(owner);
                        has_changed = true;
                    }
                }
                if has_changed && pending.insert(target) {
                    queue.push(target);
                }
            }
        }
    }

    fn finish(self) -> HookOwnership {
        let mut findings: FxHashMap<String, Vec<Finding>> = FxHashMap::default();
        for hook in self.records.iter().filter(|it| it.is_hook && it.is_target) {
            let owner = hook.owners.first().map(|owner| &self.records[*owner]);
            if hook.owners.len() >= 2 || owner.is_some_and(|owner| owner.file == hook.file) {
                continue;
            }
            let message = if let Some(reason) = &hook.reason {
                format!(
                    "Cannot determine all consumers of Hook \"{}\": {reason}. No colocation decision was made.",
                    hook.name
                )
            } else if let Some(owner) = owner {
                format!(
                    "Hook \"{}\" is used only by component \"{}\". Move its definition to module scope in \"{}\" so its component-specific ownership is explicit.",
                    hook.name,
                    owner.name,
                    relative_path(&self.root, &owner.file)
                )
            } else {
                continue;
            };
            let place = hook.node.name().unwrap_or(hook.node);
            let span =
                Span::new(start_of(hook.source, place), place.end().expect_source("a parsed node"));
            findings.entry(hook.file.clone()).or_default().push(Finding { span, message });
        }
        let real_paths = self
            .files
            .into_iter()
            .map(|(source, info)| (source.file_name().to_string(), info.path.clone()))
            .collect();
        HookOwnership { real_paths, findings }
    }
}

/// Path in `import … from` or `export … from`, if the statement also loads the module at run time.
fn runtime_module_specifier(statement: P<Node>) -> Option<P<Node>> {
    let (specifier, bindings, has_default) = match statement.kind() {
        Kind::ImportDeclaration => {
            let import = statement.as_import_declaration();
            let clause = import.import_clause;
            if clause.is_some_and(is_type_only_clause) {
                return None;
            }
            let clause = clause.map(|clause| clause.as_import_clause());
            let bindings = clause.and_then(|clause| clause.named_bindings);
            let has_default = clause.is_some_and(|clause| clause.name.is_some());
            (import.module_specifier, bindings, has_default)
        }
        Kind::ExportDeclaration => {
            let export = statement.as_export_declaration();
            if export.is_type_only {
                return None;
            }
            (export.module_specifier?, export.export_clause, false)
        }
        _ => return None,
    };
    // `import { type A } from` loads nothing
    let is_type_only = |bindings: P<Node>| match bindings.kind() {
        Kind::NamedImports => {
            let elements = bindings.as_named_imports().elements.nodes();
            !elements.is_empty() && elements.iter().all(|it| it.as_import_specifier().is_type_only)
        }
        Kind::NamedExports => {
            let elements = bindings.as_named_exports().elements.nodes();
            !elements.is_empty() && elements.iter().all(|it| it.as_export_specifier().is_type_only)
        }
        _ => false,
    };
    (has_default || !bindings.is_some_and(is_type_only)).then_some(specifier)
}

/// Statements of a file or of `declare module 'a' { … }`.
fn statements_of(module: P<Node>) -> &'static [P<Node>] {
    match module.kind() {
        Kind::SourceFile => module.as_source_file().statements.nodes(),
        Kind::ModuleDeclaration => module
            .body()
            .filter(|body| body.kind() == Kind::ModuleBlock)
            .map_or(&[], |body| body.as_module_block().statements.nodes()),
        _ => &[],
    }
}

/// `returnsJSX`, whether the function itself gives back an element, not one inside of it.
fn returns_jsx(function: P<Node>) -> bool {
    fn has_jsx(node: P<Node>) -> bool {
        !ast::is_function_like(node)
            && (matches!(
                node.kind(),
                Kind::JsxElement | Kind::JsxSelfClosingElement | Kind::JsxFragment
            ) || node.for_each_child(&mut |child| has_jsx(child)))
    }
    fn has_jsx_return(node: P<Node>) -> bool {
        if ast::is_function_like(node) {
            return false;
        }
        if node.kind() == Kind::ReturnStatement
            && let Some(value) = node.expression()
        {
            return has_jsx(value);
        }
        node.for_each_child(&mut |child| has_jsx_return(child))
    }
    function.body().is_some_and(|body| {
        if body.kind() == Kind::Block { has_jsx_return(body) } else { has_jsx(body) }
    })
}
