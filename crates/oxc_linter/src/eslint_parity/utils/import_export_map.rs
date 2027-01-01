//! What a module exports, the way `eslint-plugin-import` sees it (`src/exportMap/`).

use std::sync::Arc;

use rustc_hash::FxHashSet;

use oxc_ast::ast::{
    BindingIdentifier, Declaration, ExportDefaultDeclarationKind, ExportFromDeclaration,
    ExportSpecifier, Expression, ImportDeclarationSpecifier, ModuleExportName, Program, Statement,
    StringLiteral, TSNamespaceDeclaration, TSNamespaceDeclarationBody,
};
use oxc_span::GetSpan;

use super::{
    import::Original,
    import_file::ImportContext,
    import_module::{
        Edge, OrderedMap, ParseError, ParsedModule, Reader, Target, for_each_name, is_maybe_module,
        name_of, parse,
    },
};

/// The `ExportMap` of one file.
#[derive(Debug, Default)]
pub struct ExportMap {
    pub path: String,
    pub error: Option<ParseError>,
    /// `parseGoal === 'Module'`. A file with nothing but `import()` leaves it open.
    pub is_module: bool,
    /// Names that the file itself exports. The original calls it `namespace`.
    pub own: OrderedMap<OwnExport>,
    pub reexports: OrderedMap<Reexport>,
    /// The files behind `export * from`. The original also counts `export * as a from`.
    pub stars: Vec<Target>,
    /// Everything that the file imports or exports from, `import()` first.
    pub edges: Vec<Edge>,
    /// What the comment with `@module` says about `@deprecated`.
    pub deprecation: Option<String>,
}

#[derive(Debug, Default)]
pub struct OwnExport {
    /// The module, if the export is a whole module.
    pub namespace: Option<Target>,
    pub deprecation: Option<String>,
}

#[derive(Debug)]
pub struct Reexport {
    pub local: String,
    pub target: Target,
}

/// The answer to the question what a name stands for.
pub enum Export {
    Missing,
    /// It is there, but comes from a file that the original does not read.
    Unknown,
    /// The file that declares the name, and the name there.
    Found(Arc<ExportMap>, String),
}

impl Export {
    pub fn is_missing(&self) -> bool {
        matches!(self, Self::Missing)
    }

    pub fn own(&self) -> Option<&OwnExport> {
        let Self::Found(map, name) = self else { return None };
        map.own.get(name)
    }

    /// The module that the export stands for, if it is a whole module.
    pub fn namespace(&self, imports: &ImportContext) -> Option<Arc<ExportMap>> {
        let Self::Found(map, name) = self else { return None };
        imports.export_map_of(map.own.get(name)?.namespace.as_ref()?, &map.path)
    }
}

impl ImportContext<'_, '_> {
    /// `ExportMapBuilder.get`: the exports of a module that the linted file names.
    pub fn export_map(&self, specifier: &str) -> Option<Arc<ExportMap>> {
        self.export_map_at(self.resolve(specifier).path()?)
    }

    pub fn export_map_of(&self, target: &Target, from: &str) -> Option<Arc<ExportMap>> {
        self.export_map_at(&target.path(from, self)?)
    }

    /// `ExportMapBuilder.for`: the exports of a file.
    pub fn export_map_at(&self, path: &str) -> Option<Arc<ExportMap>> {
        if let Some(known) = self.export_maps().borrow().get(path) {
            return known.clone();
        }
        let settings = self.settings;
        let map = if settings.is_ignored(path) {
            None
        } else {
            let reader = settings.reader_of(path, self.ctx.source_type().is_typescript());
            settings.export_maps.get_or_read(path, reader, |text| read(path, text, reader, self))
        };
        self.export_maps().borrow_mut().insert(path.to_string(), map.clone());
        map
    }
}

/// @returns `None` for a file that is no module.
fn read(path: &str, text: &str, reader: Reader, imports: &ImportContext) -> Option<ExportMap> {
    if !is_maybe_module(text, Original::Import) {
        return None;
    }
    match parse(path, text, reader, imports, |module| Builder::build(path, module, imports)) {
        Ok(map) => map,
        Err(error) => {
            Some(ExportMap { path: path.to_string(), error: Some(error), ..ExportMap::default() })
        }
    }
}

struct Builder<'m, 'p, 'a> {
    map: ExportMap,
    module: &'m ParsedModule<'p, 'a>,
    /// `import * as a from 'b'` so far, by name.
    namespaces: Vec<(String, String)>,
    /// `esModuleInterop` of `tsconfig.json`.
    has_interop: bool,
}

impl<'a> Builder<'_, '_, 'a> {
    fn build(path: &str, module: &ParsedModule, imports: &ImportContext) -> Option<ExportMap> {
        let mut builder = Builder {
            map: ExportMap { path: path.to_string(), ..ExportMap::default() },
            module,
            namespaces: vec![],
            has_interop: imports.settings.tsconfig().has_interop,
        };
        let has_dynamic_imports = builder.add_dynamic_imports();
        builder.map.is_module = is_module(module.program);
        if !builder.map.is_module && !has_dynamic_imports {
            return None;
        }
        builder.map.deprecation = module.module_deprecation();
        for statement in &module.program.body {
            builder.add_statement(statement);
        }
        let mut map = builder.map;
        if builder.has_interop && !map.own.is_empty() && !map.own.contains_key("default") {
            map.own.insert("default".to_string(), OwnExport::default());
        }
        Some(map)
    }

    fn add_dynamic_imports(&mut self) -> bool {
        let mut has_any = false;
        let mut edges: Vec<Edge> = vec![];
        self.module.for_each_dynamic_import(|import| {
            has_any = true;
            let Expression::StringLiteral(source) = import.source.without_parentheses() else {
                return;
            };
            let Some(specifier) = source.value.as_str() else { return };
            edges.push(Edge {
                target: Target::new(specifier),
                start: source.span.start,
                line: self.module.line_of(source.span.start),
                is_type_only: false,
                is_dynamic: true,
                names: vec![],
                has_default: false,
                has_namespace: true,
            });
        });
        self.map.edges = edges;
        has_any
    }

    fn deprecation(&self, starts: &[u32]) -> OwnExport {
        OwnExport { namespace: None, deprecation: self.module.deprecation_of(starts) }
    }

    /// Adds what an exported variable holds, if that is a module.
    fn with_namespace(&self, mut export: OwnExport, local: &str) -> OwnExport {
        let found = self.namespaces.iter().rfind(|(name, _)| name == local);
        export.namespace = found.map(|(_, specifier)| Target::new(specifier));
        export
    }

    fn add_edge(&mut self, source: &StringLiteral, is_type_only: bool) -> Option<&mut Edge> {
        self.map.edges.push(Edge {
            target: Target::new(source.value.as_str()?),
            start: source.span.start,
            line: self.module.line_of(source.span.start),
            is_type_only,
            is_dynamic: false,
            names: vec![],
            has_default: false,
            has_namespace: false,
        });
        self.map.edges.last_mut()
    }

    fn add_statement(&mut self, statement: &Statement<'a>) {
        match statement {
            Statement::ImportDeclaration(import) => {
                let specifiers = import.specifiers.as_ref().map_or(&[][..], |it| it.as_slice());
                let has_only_types = !specifiers.is_empty()
                    && specifiers.iter().all(|specifier| {
                        matches!(specifier, ImportDeclarationSpecifier::ImportSpecifier(specifier)
                            if specifier.import_kind.is_type())
                    });
                let is_type_only = import.import_kind.is_type() || has_only_types;
                let Some(edge) = self.add_edge(&import.source, is_type_only) else { return };
                let mut namespace = None;
                for specifier in specifiers {
                    match specifier {
                        ImportDeclarationSpecifier::ImportSpecifier(specifier) => {
                            edge.names.push(name_of(&specifier.imported));
                        }
                        ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => {
                            edge.has_default = true;
                        }
                        ImportDeclarationSpecifier::ImportNamespaceSpecifier(specifier) => {
                            edge.has_namespace = true;
                            namespace = Some(specifier.local.name.to_string());
                        }
                    }
                }
                let specifier = edge.target.specifier.clone();
                self.namespaces.extend(namespace.map(|name| (name, specifier)));
            }
            Statement::ExportDefaultDeclaration(export) => {
                let mut own = self.deprecation(&[export.span.start]);
                if let Some(name) = identifier_of(&export.declaration) {
                    own = self.with_namespace(own, name);
                }
                self.map.own.insert("default".to_string(), own);
            }
            Statement::ExportAllDeclaration(export) => {
                let is_type_only = export.export_kind.is_type();
                let Some(edge) = self.add_edge(&export.source, is_type_only) else { return };
                let target = Target::new(&edge.target.specifier);
                self.map.stars.push(target);
                if let Some(exported) = &export.exported {
                    // The original means to add the module here, but looks for the name of a text
                    self.map.own.insert(name_of(exported), OwnExport::default());
                }
            }
            Statement::ExportNamedDeclaration(export) => {
                for specifier in &export.specifiers {
                    let own = self.with_namespace(OwnExport::default(), &name_of(&specifier.local));
                    self.map.own.insert(name_of(&specifier.exported), own);
                }
            }
            Statement::ExportFromDeclaration(export) => {
                self.add_edge(&export.source, false);
                for specifier in &export.specifiers {
                    self.add_reexport(specifier, export);
                }
            }
            Statement::ExportDeclaration(export) => {
                self.add_declaration(&export.declaration, export.span.start);
            }
            Statement::TSExportAssignment(export) => {
                let name = match &export.expression {
                    Expression::Identifier(name) => Some(name.name.as_str()),
                    Expression::ClassExpression(class) => {
                        class.id.as_ref().map(|id| id.name.as_str())
                    }
                    Expression::FunctionExpression(function) => {
                        function.id.as_ref().map(|id| id.name.as_str())
                    }
                    _ => None,
                };
                self.add_export_assignment(name, export.span.start);
            }
            Statement::TSNamespaceExportDeclaration(export) if self.has_interop => {
                self.add_export_assignment(Some(export.id.name.as_str()), export.span.start);
            }
            _ => {}
        }
    }

    fn add_reexport(&mut self, specifier: &ExportSpecifier, export: &ExportFromDeclaration) {
        // The original does not read a name in quotes here
        let name = |name: &ModuleExportName| match name {
            ModuleExportName::StringLiteral(_) => "\0undefined".to_string(),
            name => name_of(name),
        };
        let Some(source) = export.source.value.as_str() else { return };
        let local = if self.module.is_default_from(export, specifier) {
            "default".to_string()
        } else {
            name(&specifier.local)
        };
        let reexport = Reexport { local, target: Target::new(source) };
        self.map.reexports.insert(name(&specifier.exported), reexport);
    }

    fn add_declaration(&mut self, declaration: &Declaration<'a>, start: u32) {
        let name = match declaration {
            Declaration::VariableDeclaration(declaration) => {
                for declarator in &declaration.declarations {
                    let starts = [declarator.span.start, start];
                    for_each_name(&declarator.id, &mut |name| {
                        let own = self.deprecation(&starts);
                        self.map.own.insert(name.name.to_string(), own);
                    });
                }
                return;
            }
            Declaration::TSImportEqualsDeclaration(_) => return,
            declaration => {
                if self.module.is_opaque_type(start) {
                    return;
                }
                name_of_declaration(declaration)
            }
        };
        let own = self.deprecation(&[start]);
        self.map.own.insert(name.unwrap_or("\0undefined").to_string(), own);
    }

    /// `export = a`, where the declarations of `a` say what the module exports.
    fn add_export_assignment(&mut self, name: Option<&str>, start: u32) {
        let program = self.module.program;
        let declares = |statement: &&Statement<'a>| {
            let Some(declaration) = statement.as_declaration() else { return false };
            if let Declaration::VariableDeclaration(declaration) = declaration {
                return declaration.declarations.iter().any(|declarator| {
                    let own = declarator.id.get_binding_identifier();
                    own.map(|own| own.name.as_str()) == name
                });
            }
            // The original leaves out a function with a body
            let is_function = matches!(declaration, Declaration::FunctionDeclaration(function)
                if function.body.is_some());
            !is_function && name.is_some() && name_of_declaration(declaration) == name
        };
        let declarations: Vec<&Statement<'a>> = program.body.iter().filter(declares).collect();
        if declarations.is_empty() {
            // It exports something from elsewhere
            let own = self.deprecation(&[start]);
            self.map.own.insert("default".to_string(), own);
            return;
        }
        if self.has_interop && !self.map.own.contains_key("default") {
            self.map.own.insert("default".to_string(), OwnExport::default());
        }
        for statement in declarations {
            if let Statement::TSNamespaceDeclaration(namespace) = statement {
                self.add_members(namespace);
            } else {
                let own = self.deprecation(&[statement.span().start]);
                self.map.own.insert("default".to_string(), own);
            }
        }
    }

    /// Adds everything in a namespace, also what it does not export.
    fn add_members(&mut self, namespace: &TSNamespaceDeclaration<'a>) {
        let TSNamespaceDeclarationBody::TSModuleBlock(block) = &namespace.body else { return };
        for statement in &block.body {
            let declaration = match statement {
                Statement::ExportDeclaration(export) => Some(&export.declaration),
                statement => statement.as_declaration(),
            };
            let start = statement.span().start;
            match declaration {
                Some(Declaration::VariableDeclaration(declaration)) => {
                    let starts = [namespace.span.start, declaration.span.start, start];
                    for declarator in &declaration.declarations {
                        for_each_name(&declarator.id, &mut |name| {
                            let own = self.deprecation(&starts);
                            self.map.own.insert(name.name.to_string(), own);
                        });
                    }
                }
                Some(declaration) => {
                    if let Some(name) = name_of_declaration(declaration) {
                        let own = self.deprecation(&[start]);
                        self.map.own.insert(name.to_string(), own);
                    }
                }
                None => {}
            }
        }
    }
}

/// Name of a declaration, or `None` for one without a plain name such as `namespace a.b {}`.
pub fn name_of_declaration<'d>(declaration: &'d Declaration<'_>) -> Option<&'d str> {
    // `export declare global {}` exports this name for the originals
    if matches!(declaration, Declaration::TSGlobalDeclaration(_)) {
        return Some("global");
    }
    id_of_declaration(declaration).map(|id| id.name.as_str())
}

pub fn id_of_declaration<'d, 'a>(
    declaration: &'d Declaration<'a>,
) -> Option<&'d BindingIdentifier<'a>> {
    Some(match declaration {
        Declaration::FunctionDeclaration(function) => function.id.as_ref()?,
        Declaration::ClassDeclaration(class) => class.id.as_ref()?,
        Declaration::TSTypeAliasDeclaration(alias) => &alias.id,
        Declaration::TSInterfaceDeclaration(interface) => &interface.id,
        Declaration::TSEnumDeclaration(declaration) => &declaration.id,
        Declaration::TSImportEqualsDeclaration(import) => &import.id,
        Declaration::TSNamespaceDeclaration(namespace) => {
            if matches!(namespace.body, TSNamespaceDeclarationBody::TSNamespaceDeclaration(_)) {
                return None;
            }
            &namespace.id
        }
        Declaration::VariableDeclaration(_)
        | Declaration::TSExternalModuleDeclaration(_)
        | Declaration::TSGlobalDeclaration(_) => return None,
    })
}

/// Name of the variable in `export default a`.
pub fn identifier_of<'d>(declaration: &'d ExportDefaultDeclarationKind<'_>) -> Option<&'d str> {
    match declaration.as_expression()?.without_parentheses() {
        Expression::Identifier(name) => Some(name.name.as_str()),
        _ => None,
    }
}

/// Whether a statement makes the file a module.
pub fn is_module(program: &Program) -> bool {
    program.body.iter().any(|statement| {
        matches!(
            statement,
            Statement::ImportDeclaration(_)
                | Statement::ExportDefaultDeclaration(_)
                | Statement::ExportAllDeclaration(_)
                | Statement::ExportNamedDeclaration(_)
                | Statement::ExportFromDeclaration(_)
                | Statement::ExportDeclaration(_)
                | Statement::TSExportAssignment(_)
        )
    })
}

/// Files that a search went through. The original would never end in a circle.
type Seen = FxHashSet<(String, String)>;

impl ExportMap {
    fn star_maps(&self, imports: &ImportContext) -> impl Iterator<Item = Option<Arc<Self>>> {
        // Two statements for the same file count once
        let mut paths: Vec<Arc<str>> = vec![];
        for star in &self.stars {
            if let Some(path) = star.path(&self.path, imports)
                && !paths.contains(&path)
            {
                paths.push(path);
            }
        }
        paths.into_iter().map(|path| imports.export_map_at(&path))
    }

    /// Paths of the files behind `export * from` that the original can read.
    pub fn star_paths(&self, imports: &ImportContext) -> Vec<String> {
        self.star_maps(imports).flatten().map(|map| map.path.clone()).collect()
    }

    /// Whether the file exports anything. The original counts the names.
    pub fn has_exports(&self, imports: &ImportContext) -> bool {
        self.has_any(imports, &mut FxHashSet::default())
    }

    fn has_any(&self, imports: &ImportContext, seen: &mut FxHashSet<String>) -> bool {
        !self.own.is_empty()
            || !self.reexports.is_empty()
            || (seen.insert(self.path.clone())
                && self.star_maps(imports).flatten().any(|map| map.has_any(imports, seen)))
    }

    /// Whether the file exports a name.
    pub fn has(&self, name: &str, imports: &ImportContext) -> bool {
        self.has_name(name, imports, &mut FxHashSet::default())
    }

    fn has_name(&self, name: &str, imports: &ImportContext, seen: &mut FxHashSet<String>) -> bool {
        self.own.contains_key(name)
            || self.reexports.contains_key(name)
            || (name != "default"
                && seen.insert(self.path.clone())
                && self.star_maps(imports).flatten().any(|map| map.has_name(name, imports, seen)))
    }

    /// Finds the declaration of a name.
    pub fn get(self: &Arc<Self>, name: &str, imports: &ImportContext) -> Export {
        self.find(name, imports, &mut Seen::default())
    }

    fn find(self: &Arc<Self>, name: &str, imports: &ImportContext, seen: &mut Seen) -> Export {
        if self.own.contains_key(name) {
            return Export::Found(Arc::clone(self), name.to_string());
        }
        if !seen.insert((self.path.clone(), name.to_string())) {
            return Export::Missing;
        }
        if let Some(reexport) = self.reexports.get(name) {
            let Some(map) = imports.export_map_of(&reexport.target, &self.path) else {
                return Export::Unknown;
            };
            return map.find(&reexport.local, imports, seen);
        }
        if name == "default" {
            return Export::Missing;
        }
        for map in self.star_maps(imports).flatten().filter(|map| map.path != self.path) {
            let found = map.find(name, imports, seen);
            if !found.is_missing() {
                return found;
            }
        }
        Export::Missing
    }

    /// Follows a name to its declaration.
    ///
    /// # Errors
    /// Returns the files on the way if the name is not there.
    pub fn find_deep(&self, name: &str, imports: &ImportContext) -> Result<(), Vec<String>> {
        self.follow(name, imports, &mut Seen::default())
    }

    fn follow(
        &self,
        name: &str,
        imports: &ImportContext,
        seen: &mut Seen,
    ) -> Result<(), Vec<String>> {
        let not_here = || Err(vec![self.path.clone()]);
        if self.own.contains_key(name) {
            return Ok(());
        }
        if !seen.insert((self.path.clone(), name.to_string())) {
            return not_here();
        }
        if let Some(reexport) = self.reexports.get(name) {
            let Some(map) = imports.export_map_of(&reexport.target, &self.path) else {
                return Ok(());
            };
            if map.path == self.path && reexport.local == name {
                return not_here();
            }
            return map.follow(&reexport.local, imports, seen).map_err(|mut paths| {
                paths.insert(0, self.path.clone());
                paths
            });
        }
        if name != "default" {
            for map in self.star_maps(imports) {
                // Nobody knows what such a file exports
                let Some(map) = map else { return Ok(()) };
                if map.path != self.path && map.follow(name, imports, seen).is_ok() {
                    return Ok(());
                }
            }
        }
        not_here()
    }

    /// Calls a function for each exported name. A name can come more than once.
    pub fn for_each(&self, imports: &ImportContext, call: &mut dyn FnMut(&str)) {
        self.for_each_unseen(imports, call, &mut FxHashSet::default());
    }

    fn for_each_unseen(
        &self,
        imports: &ImportContext,
        call: &mut dyn FnMut(&str),
        seen: &mut FxHashSet<String>,
    ) {
        self.own.keys().chain(self.reexports.keys()).for_each(|name| call(name));
        if !seen.insert(self.path.clone()) {
            return;
        }
        for map in self.star_maps(imports).flatten() {
            map.for_each_unseen(
                imports,
                &mut |name: &str| {
                    if name != "default" {
                        call(name);
                    }
                },
                seen,
            );
        }
    }
}
