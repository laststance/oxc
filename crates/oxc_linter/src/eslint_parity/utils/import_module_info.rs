//! What a module exports, the way `eslint-plugin-import-x` sees it (`src/core/`).

use std::sync::{Arc, OnceLock};

use rustc_hash::FxHashSet;

use oxc_ast::ast::{
    BindingPattern, Declaration, ExportDefaultDeclarationKind, ExportFromDeclaration,
    ExportSpecifier, Expression, ImportDeclarationSpecifier, ObjectPropertyKind, Statement,
    StringLiteral, TSNamespaceDeclaration, TSNamespaceDeclarationBody, TSNamespaceDeclarationKind,
};
use oxc_ecmascript::BoundNames;
use oxc_span::GetSpan;

use super::{
    broken_module::{has_other_export, has_type_export, keep_module_statements},
    import::Original,
    import_babel::has_default_from,
    import_default_name,
    import_export_map::{identifier_of, is_module, name_of_declaration},
    import_file::ImportContext,
    import_module::{
        Edge, OrderedMap, ParseError, ParsedModule, Reader, Target, for_each_name, group_by_path,
        is_maybe_module, name_of, parse,
    },
    js_text::js_text,
    node_path,
};

/// What a name can be used as. A class is both.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Kind {
    Type,
    #[default]
    Value,
    Both,
}

impl Kind {
    fn union(self, other: Self) -> Self {
        if self == other { self } else { Self::Both }
    }

    pub fn has_value(self) -> bool {
        self != Self::Type
    }
}

/// What a name can be used as, if that is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KindOf {
    /// The module does not export it, or only the type of something that has none.
    Nothing,
    /// It comes from a file that the original does not read.
    Unknown,
    Known(Kind),
}

/// The `ModuleInfo` of one file.
#[derive(Debug, Default)]
pub struct ModuleInfo {
    pub path: String,
    pub error: Option<ParseError>,
    /// `format === 'Module'`. A file with nothing but `import()` leaves it open.
    pub is_module: bool,
    pub own: OrderedMap<OwnExport>,
    pub reexports: OrderedMap<Link>,
    /// The files behind `export * from`.
    pub stars: Vec<Star>,
    pub edges: Vec<Edge>,
    /// What the comment with `@module` says about `@deprecated`.
    pub deprecation: Option<String>,
    /// Name of the default export in its own file.
    pub default_name: Option<DefaultName>,
    pub surface: Surface,
    pub has_source_default: bool,
    /// Names from `@typedef` and `@callback`, or `None` if there can be more elsewhere.
    jsdoc_types: Option<FxHashSet<String>>,
}

/// Exports and declarations of a file. A file with more exports than declarations passes others on.
#[derive(Debug, Default, Clone, Copy)]
pub struct Surface {
    pub exports: usize,
    pub declarations: usize,
}

impl Surface {
    /// Whether the file is a barrel: it mostly exports what other files declare.
    pub fn is_barrel(self, most_exports: f64) -> bool {
        #[expect(clippy::cast_precision_loss, reason = "no file has that many exports")]
        let exports = self.exports as f64;
        self.exports > self.declarations && exports > most_exports
    }
}

#[derive(Debug, Clone)]
pub struct DefaultName {
    pub name: String,
    /// Whether it is the name of a variable, and not of a function or class.
    pub is_variable: bool,
}

#[derive(Debug, Default)]
pub struct OwnExport {
    /// The module, if the export is a whole module.
    pub namespace: Option<Target>,
    pub deprecation: Option<String>,
    /// The name comes from a namespace after `export =`, and no `export` names it.
    pub is_inferred: bool,
    pub kind: Kind,
    pub is_type_only: bool,
    /// The import that the exported name comes from.
    pub alias: Option<Link>,
}

/// A name in another file.
#[derive(Debug)]
pub struct Link {
    pub local: String,
    pub target: Target,
    pub is_type_only: bool,
}

#[derive(Debug)]
pub struct Star {
    pub target: Target,
    pub is_type_only: bool,
}

/// The answer to the question what a name stands for.
pub enum Export {
    Missing,
    /// It is there, but comes from a file that the original does not read.
    Unknown,
    /// The file that declares the name, and the name there.
    Found(Arc<ModuleInfo>, String),
}

impl Export {
    pub fn is_missing(&self) -> bool {
        matches!(self, Self::Missing)
    }

    pub fn own(&self) -> Option<&OwnExport> {
        let Self::Found(info, name) = self else { return None };
        info.own.get(name)
    }

    /// The module that the export stands for, if it is a whole module.
    pub fn namespace(&self, imports: &ImportContext) -> Option<Arc<ModuleInfo>> {
        let Self::Found(info, name) = self else { return None };
        imports.module_info_of(info.own.get(name)?.namespace.as_ref()?, &info.path)
    }
}

impl ImportContext<'_, '_> {
    /// `ModuleInfo.get`: the module that the linted file names.
    pub fn module_info(&self, specifier: &str) -> Option<Arc<ModuleInfo>> {
        self.module_info_at(self.resolve(specifier).path()?)
    }

    pub fn module_info_of(&self, target: &Target, from: &str) -> Option<Arc<ModuleInfo>> {
        self.module_info_at(&target.path(from, self)?)
    }

    pub fn module_info_at(&self, path: &str) -> Option<Arc<ModuleInfo>> {
        if let Some(known) = self.module_infos().borrow().get(path) {
            return known.clone();
        }
        let settings = self.settings;
        let info = if settings.is_ignored(path) {
            None
        } else {
            let reader = settings.reader_of(path, self.ctx.source_type().is_typescript());
            settings.module_infos.get_or_read(path, reader, |text| read(path, text, reader, self))
        };
        self.module_infos().borrow_mut().insert(path.to_string(), info.clone());
        info
    }
}

/// Whether the original reads a file with its lexer, which knows less than a parser.
fn is_lexed(path: &str, text: &str, imports: &ImportContext) -> bool {
    matches!(node_path::extname(path), ".js" | ".mjs" | ".cjs")
        && imports.settings.alternate_parser(path).is_none()
        && !has_type_export(text)
        // The lexer loses imports after these two characters
        && !text.contains(['\u{2028}', '\u{2029}'])
}

/// @returns `None` for a file that is no module.
fn read(path: &str, text: &str, reader: Reader, imports: &ImportContext) -> Option<ModuleInfo> {
    if is_lexed(path, text, imports) {
        // The lexer only takes JavaScript, and accepts most mistakes
        let build =
            |module: &ParsedModule| (Builder::build(path, module, imports, true), module.is_broken);
        let lexed = parse(path, text, Reader::Lexer, imports, build)
            .ok()
            // In a file with a mistake, the lexer can stop where Oxc goes on, such as at `</b>`
            .filter(|(_, is_broken)| !is_broken || keep_module_statements(text).is_some())
            .or_else(|| {
                let kept = keep_module_statements(text)?;
                parse(path, &kept, Reader::Lexer, imports, |it| build(&it.of_broken(text))).ok()
            });
        if let Some((info, is_broken)) = lexed {
            let mut info = info?;
            let needs_parser = has_other_export(text) || (info.is_module && has_default_from(text));
            if needs_parser {
                return read_parsed(path, text, reader, imports);
            }
            if is_broken
                && let Ok(Some(parsed)) = parse(path, text, reader, imports, |module| {
                    Builder::build(path, module, imports, false)
                })
            {
                info.add_parsed(parsed);
            }
            return Some(info);
        }
    }
    read_parsed(path, text, reader, imports)
}

/// @returns `None` for a file that is no module.
fn read_parsed(
    path: &str,
    text: &str,
    reader: Reader,
    imports: &ImportContext,
) -> Option<ModuleInfo> {
    if !is_maybe_module(text, Original::ImportX) {
        return None;
    }
    let build = |module: &ParsedModule| Builder::build(path, module, imports, false);
    match parse(path, text, reader, imports, build) {
        Ok(info) => info,
        Err(error) => {
            Some(ModuleInfo { path: path.to_string(), error: Some(error), ..ModuleInfo::default() })
        }
    }
}

struct Builder<'m, 'p, 'a> {
    info: ModuleInfo,
    module: &'m ParsedModule<'p, 'a>,
    is_lexed: bool,
    /// `import * as a from 'b'` and `export * as a from 'b'` so far, by name.
    namespaces: Vec<(String, String)>,
    /// What the names at the top of the file stand for.
    bindings: OnceLock<Vec<(String, Binding)>>,
    allows_synthetic_default: bool,
}

#[derive(Debug, Clone, Default)]
struct Binding {
    kind: Kind,
    is_type_only: bool,
    /// Name, specifier and whether the import is only for types.
    alias: Option<(String, String, bool)>,
}

impl<'a> Builder<'_, '_, 'a> {
    fn build(
        path: &str,
        module: &ParsedModule,
        imports: &ImportContext,
        is_lexed: bool,
    ) -> Option<ModuleInfo> {
        let tsconfig = imports.settings.tsconfig();
        let mut builder = Builder {
            info: ModuleInfo { path: path.to_string(), ..ModuleInfo::default() },
            module,
            is_lexed,
            namespaces: vec![],
            bindings: OnceLock::new(),
            allows_synthetic_default: tsconfig.has_interop || tsconfig.allows_synthetic_default,
        };
        let has_dynamic_imports = builder.add_dynamic_imports();
        builder.info.is_module = is_module(module.program);
        if !builder.info.is_module && !has_dynamic_imports {
            return None;
        }
        for statement in &module.program.body {
            builder.add_statement(statement);
        }
        let mut info = builder.info;
        info.deprecation = module.module_deprecation();
        if module.is_broken {
            for edge in &mut info.edges {
                edge.names.clear();
                edge.has_default = false;
                edge.has_namespace = false;
            }
        } else {
            info.surface = surface_of(&module.program.body, module.is_babel);
        }
        if is_lexed {
            // The lexer gives them in the order of the file, and names of whole modules last
            info.edges.sort_by_key(|edge| edge.start);
            info.own.sort_by_cached_key(|_, own| own.namespace.is_some());
        }
        let is_in_package = info.path.split('/').any(|part| part == "node_modules");
        if info.stars.is_empty() && !is_in_package && !module.is_broken {
            info.jsdoc_types = Some(module.jsdoc_types());
        }
        info.has_source_default = info.own.contains_key("default");
        if tsconfig.has_interop && !info.own.is_empty() && !info.has_source_default {
            info.own.insert("default".to_string(), OwnExport::default());
        }
        Some(info)
    }

    fn add_dynamic_imports(&mut self) -> bool {
        let mut has_any = false;
        let mut edges = vec![];
        self.module.for_each_dynamic_import(|import| {
            has_any = true;
            if let Expression::StringLiteral(source) = import.source.without_parentheses()
                && let Some(specifier) = source.value.as_str()
            {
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
            }
        });
        self.info.edges = edges;
        has_any
    }

    fn deprecation(&self, starts: &[u32]) -> Option<String> {
        self.module.deprecation_of(starts)
    }

    /// The export of a name that the file has declared or imported.
    fn export_of(&self, local: &str) -> OwnExport {
        let namespace = self.namespaces.iter().rfind(|(name, _)| name == local);
        let namespace = namespace.map(|(_, specifier)| Target::new(specifier));
        if self.is_lexed {
            return OwnExport { namespace, ..OwnExport::default() };
        }
        let bindings = self.bindings.get_or_init(|| self.collect_bindings());
        let binding = bindings.iter().rfind(|(name, _)| name == local);
        let Binding { kind, is_type_only, alias } =
            binding.map_or_default(|(_, binding)| binding.clone());
        let alias = alias.map(|(local, specifier, is_type_only)| Link {
            local,
            target: Target::new(&specifier),
            is_type_only,
        });
        OwnExport { namespace, kind, is_type_only, alias, ..OwnExport::default() }
    }

    fn collect_bindings(&self) -> Vec<(String, Binding)> {
        let mut bindings: Vec<(String, Binding)> = vec![];
        let mut declare = |name: &str, kind: Kind| {
            let previous = bindings.iter_mut().rfind(|(known, _)| known == name);
            if let Some((_, binding)) = previous {
                // An import that shares its name with a declaration counts as a value
                *binding = Binding { kind: binding.kind.union(kind), ..Binding::default() };
            } else {
                bindings.push((name.to_string(), Binding { kind, ..Binding::default() }));
            }
        };
        let mut imported = vec![];
        for statement in &self.module.program.body {
            let declaration = match statement {
                Statement::ImportDeclaration(import) => {
                    let is_type_only = import.import_kind.is_type();
                    for specifier in import.specifiers.iter().flatten() {
                        let mut binding = Binding::default();
                        let source = js_text(import.source.value).into_owned();
                        match specifier {
                            ImportDeclarationSpecifier::ImportSpecifier(specifier) => {
                                let is_type_only = is_type_only || specifier.import_kind.is_type();
                                let name = name_of(&specifier.imported);
                                binding.alias = Some((name, source, is_type_only));
                            }
                            ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => {
                                binding.alias = Some(("default".to_string(), source, is_type_only));
                            }
                            ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) => {
                                binding.is_type_only = is_type_only;
                            }
                        }
                        imported.push((specifier.local().name.to_string(), binding));
                    }
                    continue;
                }
                Statement::TSImportEqualsDeclaration(import) => {
                    let is_type_only = import.import_kind.is_type();
                    imported.push((
                        import.id.name.to_string(),
                        Binding { is_type_only, ..Binding::default() },
                    ));
                    continue;
                }
                Statement::ExportDeclaration(export) => &export.declaration,
                Statement::ExportDefaultDeclaration(export) => {
                    match &export.declaration {
                        ExportDefaultDeclarationKind::FunctionDeclaration(function) => {
                            if let Some(id) = &function.id {
                                declare(&id.name, Kind::Value);
                            }
                        }
                        ExportDefaultDeclarationKind::ClassDeclaration(class) => {
                            if let Some(id) = &class.id {
                                declare(&id.name, Kind::Both);
                            }
                        }
                        ExportDefaultDeclarationKind::TSInterfaceDeclaration(interface) => {
                            declare(&interface.id.name, Kind::Type);
                        }
                        _ => {}
                    }
                    continue;
                }
                statement => {
                    let Some(declaration) = statement.as_declaration() else { continue };
                    declaration
                }
            };
            if let Declaration::VariableDeclaration(declaration) = declaration {
                for declarator in &declaration.declarations {
                    for_each_name(&declarator.id, &mut |name| declare(&name.name, Kind::Value));
                }
            } else if let Some(name) = name_of_declaration(declaration) {
                declare(name, self.kind_of(declaration, statement.span().start));
            }
        }
        for (name, binding) in imported {
            if !bindings.iter().any(|(known, _)| *known == name) {
                bindings.push((name, binding));
            }
        }
        bindings
    }

    /// Adds an export. A second one of the same name makes it a type and a value.
    fn add_own(&mut self, name: &str, export: OwnExport) {
        let Some(previous) = self.info.own.get(name) else {
            self.info.own.insert(name.to_string(), export);
            return;
        };
        if self.is_lexed {
            self.info.own.insert(name.to_string(), export);
            return;
        }
        // An export for types only adds the type
        let share = |export: &OwnExport| match (export.is_type_only, export.kind) {
            (false, kind) => Some(kind),
            (true, Kind::Value) => None,
            (true, _) => Some(Kind::Type),
        };
        let kind = if previous.alias.is_some() || export.alias.is_some() {
            Kind::Both
        } else {
            match (share(previous), share(&export)) {
                (Some(a), Some(b)) => a.union(b),
                (a, b) => a.or(b).unwrap_or_default(),
            }
        };
        let merged = OwnExport { kind, alias: None, is_type_only: false, ..export };
        self.info.own.insert(name.to_string(), merged);
    }

    fn add_edge(&mut self, source: &StringLiteral, is_type_only: bool) -> Option<&mut Edge> {
        self.info.edges.push(Edge {
            target: Target::new(source.value.as_str()?),
            start: source.span.start,
            line: self.module.line_of(source.span.start),
            is_type_only,
            is_dynamic: false,
            names: vec![],
            has_default: false,
            has_namespace: false,
        });
        self.info.edges.last_mut()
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
                let identifier = identifier_of(&export.declaration);
                let own_name = match &export.declaration {
                    ExportDefaultDeclarationKind::FunctionDeclaration(it) => it.id.as_ref(),
                    ExportDefaultDeclarationKind::ClassDeclaration(it) => it.id.as_ref(),
                    _ => None,
                };
                let kind = match &export.declaration {
                    _ if self.is_lexed => Kind::Value,
                    ExportDefaultDeclarationKind::ClassDeclaration(_) => Kind::Both,
                    ExportDefaultDeclarationKind::TSInterfaceDeclaration(_) => Kind::Type,
                    _ => Kind::Value,
                };
                let mut own = identifier.map_or_else(
                    || OwnExport { kind, ..OwnExport::default() },
                    |name| self.export_of(name),
                );
                own.deprecation = self.deprecation(&[export.span.start]);
                self.add_own("default", own);
                if self.info.default_name.is_none() {
                    let text = &self.module.text[export.span.start as usize..];
                    self.info.default_name = if self.is_lexed && own_name.is_none() {
                        let name = import_default_name::find(text);
                        name.map(|name| DefaultName { name, is_variable: true })
                    } else {
                        default_name(&export.declaration)
                    };
                }
            }
            Statement::ExportAllDeclaration(export) => {
                let is_type_only = export.export_kind.is_type();
                let Some(edge) = self.add_edge(&export.source, is_type_only) else { return };
                let target = Target::new(&edge.target.specifier);
                if let Some(exported) = &export.exported {
                    let name = name_of(exported);
                    self.namespaces.push((name.clone(), target.specifier.clone()));
                    let namespace = Some(target);
                    self.add_own(
                        &name,
                        OwnExport { namespace, is_type_only, ..OwnExport::default() },
                    );
                } else {
                    self.info.stars.push(Star { target, is_type_only });
                }
            }
            Statement::ExportNamedDeclaration(export) => {
                for specifier in &export.specifiers {
                    let local = name_of(&specifier.local);
                    let exported = name_of(&specifier.exported);
                    if self.is_lexed
                        && let Some(link) = self.imported(&local)
                    {
                        self.info.reexports.insert(exported, link);
                        continue;
                    }
                    let mut own = self.export_of(&local);
                    own.is_type_only |=
                        export.export_kind.is_type() || specifier.export_kind.is_type();
                    self.add_own(&exported, own);
                    if exported == "default" && self.info.default_name.is_none() {
                        self.info.default_name =
                            Some(DefaultName { name: local, is_variable: false });
                    }
                }
            }
            Statement::ExportFromDeclaration(export) => {
                let is_type_only = export.export_kind.is_type();
                let has_only_types = !export.specifiers.is_empty()
                    && export.specifiers.iter().all(|specifier| specifier.export_kind.is_type());
                self.add_edge(&export.source, is_type_only || has_only_types);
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
            _ => {}
        }
    }

    /// What an import brings in under a name.
    ///
    /// The lexer takes `import { a } from "b"; export { a }` for `export { a } from "b"`.
    fn imported(&self, local: &str) -> Option<Link> {
        self.module.program.body.iter().find_map(|statement| {
            let Statement::ImportDeclaration(import) = statement else { return None };
            let specifier =
                import.specifiers.iter().flatten().find(|it| it.local().name == local)?;
            let name = match specifier {
                ImportDeclarationSpecifier::ImportSpecifier(it) => name_of(&it.imported),
                ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => "default".to_string(),
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) => return None,
            };
            let target = Target::new(import.source.value.as_str()?);
            Some(Link { local: name, target, is_type_only: false })
        })
    }

    fn add_reexport(&mut self, specifier: &ExportSpecifier, export: &ExportFromDeclaration) {
        let Some(source) = export.source.value.as_str() else { return };
        let link = Link {
            local: if self.module.is_default_from(export, specifier) {
                "default".to_string()
            } else {
                name_of(&specifier.local)
            },
            target: Target::new(source),
            is_type_only: export.export_kind.is_type() || specifier.export_kind.is_type(),
        };
        self.info.reexports.insert(name_of(&specifier.exported), link);
    }

    /// @param `start` - Start of the statement.
    fn kind_of(&self, declaration: &Declaration, start: u32) -> Kind {
        match kind_of(declaration) {
            // The original does not tell the types of Flow from values
            Kind::Type if self.module.is_opaque_type(start) => Kind::Value,
            Kind::Type if self.module.is_babel => Kind::Both,
            kind => kind,
        }
    }

    fn add_declaration(&mut self, declaration: &Declaration<'a>, start: u32) {
        match declaration {
            Declaration::VariableDeclaration(declaration) => {
                for declarator in &declaration.declarations {
                    let starts = [declarator.span.start, start];
                    let mut names = vec![];
                    for_each_name(&declarator.id, &mut |name| names.push(name.name));
                    for name in names {
                        let deprecation = self.deprecation(&starts);
                        self.add_own(&name, OwnExport { deprecation, ..OwnExport::default() });
                    }
                }
            }
            _ if self.module.is_opaque_type(start) => {}
            Declaration::TSImportEqualsDeclaration(import) => {
                let is_type_only = import.import_kind.is_type();
                let own = OwnExport {
                    deprecation: self.deprecation(&[start]),
                    kind: if is_type_only { Kind::Type } else { Kind::Value },
                    ..OwnExport::default()
                };
                self.add_own(&import.id.name, own);
            }
            declaration => {
                let own = OwnExport {
                    deprecation: self.deprecation(&[start]),
                    kind: if self.is_lexed {
                        Kind::Value
                    } else {
                        self.kind_of(declaration, start)
                    },
                    ..OwnExport::default()
                };
                self.add_own(name_of_declaration(declaration).unwrap_or("\0undefined"), own);
            }
        }
    }

    /// `export = a`, where the declarations of `a` say what the module exports.
    fn add_export_assignment(&mut self, name: Option<&str>, start: u32) {
        let program = self.module.program;
        let declares = |statement: &&Statement<'a>| {
            let Some(declaration) = statement.as_declaration() else { return false };
            match declaration {
                Declaration::VariableDeclaration(declaration) => {
                    declaration.declarations.iter().any(|declarator| {
                        matches!(&declarator.id, BindingPattern::BindingIdentifier(id)
                            if Some(id.name.as_str()) == name)
                    })
                }
                // `namespace a.b {}` counts for `a`
                Declaration::TSNamespaceDeclaration(namespace) => {
                    Some(namespace.id.name.as_str()) == name
                }
                // The original leaves out a function with a body
                Declaration::FunctionDeclaration(function) if function.body.is_some() => false,
                Declaration::TSImportEqualsDeclaration(_) => false,
                declaration => name.is_some() && name_of_declaration(declaration) == name,
            }
        };
        let declarations: Vec<&Statement<'a>> = program.body.iter().filter(declares).collect();
        if declarations.is_empty() {
            // It exports something from elsewhere
            let deprecation = self.deprecation(&[start]);
            self.add_own("default", OwnExport { deprecation, ..OwnExport::default() });
            return;
        }
        let is_namespace =
            |statement: &&Statement<'a>| matches!(statement, Statement::TSNamespaceDeclaration(_));
        if self.allows_synthetic_default
            && !self.info.own.contains_key("default")
            && declarations.iter().any(is_namespace)
        {
            self.add_own("default", OwnExport::default());
        }
        for statement in declarations {
            if let Statement::TSNamespaceDeclaration(namespace) = statement {
                self.add_members(namespace);
            } else {
                let own = OwnExport {
                    deprecation: self.deprecation(&[statement.span().start]),
                    kind: statement.as_declaration().map_or(Kind::Value, kind_of),
                    ..OwnExport::default()
                };
                self.add_own("default", own);
            }
        }
    }

    /// Adds everything in a namespace, also what it does not export.
    fn add_members(&mut self, namespace: &TSNamespaceDeclaration<'a>) {
        let inferred = |deprecation: Option<String>| OwnExport {
            deprecation,
            is_inferred: true,
            ..OwnExport::default()
        };
        let block = match &namespace.body {
            // `namespace a.b.c {}` only adds `b`
            TSNamespaceDeclarationBody::TSNamespaceDeclaration(inner) => {
                let own = inferred(self.deprecation(&[inner.span.start]));
                self.add_own(&inner.id.name, own);
                return;
            }
            TSNamespaceDeclarationBody::TSModuleBlock(block) => block,
        };
        if namespace.kind == TSNamespaceDeclarationKind::Namespace {
            let own = inferred(self.deprecation(&[block.span.start]));
            self.add_own(&namespace.id.name, own);
        }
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
                        let mut names = vec![];
                        for_each_name(&declarator.id, &mut |name| names.push(name.name));
                        for name in names {
                            let own = inferred(self.deprecation(&starts));
                            self.add_own(&name, own);
                        }
                    }
                }
                Some(declaration) => {
                    if let Some(name) = name_of_declaration(declaration) {
                        let own = OwnExport {
                            kind: kind_of(declaration),
                            ..inferred(self.deprecation(&[start]))
                        };
                        self.add_own(name, own);
                    }
                }
                None => {}
            }
        }
    }
}

/// What the name of a declaration can be used as.
pub fn kind_of(declaration: &Declaration) -> Kind {
    match declaration {
        Declaration::TSTypeAliasDeclaration(_) | Declaration::TSInterfaceDeclaration(_) => {
            Kind::Type
        }
        Declaration::ClassDeclaration(_) | Declaration::TSEnumDeclaration(_) => Kind::Both,
        _ => Kind::Value,
    }
}

/// Finds the name of a default export, also in calls such as `memo(Component)`.
fn default_name(declaration: &ExportDefaultDeclarationKind) -> Option<DefaultName> {
    let own = |name: &str| Some(DefaultName { name: name.to_string(), is_variable: false });
    match declaration {
        ExportDefaultDeclarationKind::FunctionDeclaration(function) => {
            // The original does not look at a function without a body
            function.body.as_ref()?;
            own(function.id.as_ref()?.name.as_str())
        }
        ExportDefaultDeclarationKind::ClassDeclaration(class) => {
            own(class.id.as_ref()?.name.as_str())
        }
        ExportDefaultDeclarationKind::TSInterfaceDeclaration(_) => None,
        declaration => {
            let mut expression = declaration.as_expression()?.without_parentheses();
            while let Expression::CallExpression(call) = expression {
                expression = call.arguments.first()?.as_expression()?.without_parentheses();
            }
            let name = match expression {
                Expression::Identifier(name) => name.name.as_str(),
                Expression::AssignmentExpression(assignment) => {
                    assignment.left.get_identifier_name()?
                }
                _ => return None,
            };
            Some(DefaultName { name: name.to_string(), is_variable: true })
        }
    }
}

fn count_names(declaration: &Declaration) -> usize {
    let Declaration::VariableDeclaration(declaration) = declaration else { return 1 };
    let mut count = 0;
    declaration.bound_names(&mut |_| count += 1);
    count
}

/// Counts the exports and declarations of a file.
///
/// @param `is_babel` - Whether Babel reads the file. The original does not count a type of Flow that is
/// not exported.
pub fn surface_of(body: &[Statement], is_babel: bool) -> Surface {
    let mut surface = Surface::default();
    for statement in body {
        let (exports, declarations) = match statement {
            Statement::ExportDeclaration(export) => match &export.declaration {
                // Also with `import type`, which the original does not look at
                Declaration::TSImportEqualsDeclaration(_) => (1, 0),
                declaration => {
                    let names = count_names(declaration);
                    // These have `exportKind: "type"`
                    let is_type = kind_of(declaration) == Kind::Type || is_ambient(declaration);
                    (if is_type { 0 } else { names }, names)
                }
            },
            Statement::ExportNamedDeclaration(export) if !export.export_kind.is_type() => {
                (count_values(&export.specifiers), 0)
            }
            Statement::ExportFromDeclaration(export) if !export.export_kind.is_type() => {
                (count_values(&export.specifiers), 0)
            }
            Statement::ExportAllDeclaration(export) => {
                (usize::from(!export.export_kind.is_type()), 0)
            }
            Statement::TSExportAssignment(_) => (1, 0),
            Statement::ExportDefaultDeclaration(export) => count_default(&export.declaration),
            statement => match statement.as_declaration() {
                Some(Declaration::TSImportEqualsDeclaration(_)) | None => (0, 0),
                Some(declaration) if is_babel && kind_of(declaration) == Kind::Type => (0, 0),
                Some(declaration) => (0, count_names(declaration)),
            },
        };
        surface.exports += exports;
        surface.declarations += declarations;
    }
    surface
}

/// `declare const a`, whose export has the kind `type`.
fn is_ambient(declaration: &Declaration) -> bool {
    declaration.declare()
}

fn count_values(specifiers: &[ExportSpecifier]) -> usize {
    specifiers.iter().filter(|specifier| !specifier.export_kind.is_type()).count()
}

fn count_default(declaration: &ExportDefaultDeclarationKind) -> (usize, usize) {
    match declaration {
        ExportDefaultDeclarationKind::FunctionDeclaration(function) => {
            (1, usize::from(function.body.is_some()))
        }
        ExportDefaultDeclarationKind::ClassDeclaration(_) => (1, 1),
        ExportDefaultDeclarationKind::TSInterfaceDeclaration(_) => (1, 0),
        declaration => match declaration.as_expression().map(Expression::without_parentheses) {
            Some(Expression::CallExpression(_)) => (0, 1),
            Some(Expression::ObjectExpression(object)) => {
                let declares = |property: &&ObjectPropertyKind| match property {
                    ObjectPropertyKind::ObjectProperty(property) => {
                        let value = property.value.get_inner_expression();
                        !matches!(value, Expression::Identifier(_)) && !value.is_member_expression()
                    }
                    ObjectPropertyKind::MethodProperty(_) => true,
                    ObjectPropertyKind::SpreadProperty(_) => false,
                };
                (object.properties.len(), object.properties.iter().filter(declares).count())
            }
            _ => (1, 0),
        },
    }
}

type Seen = FxHashSet<(String, String)>;

impl ModuleInfo {
    /// Adds what the lexer leaves to a parser, from the tree that the TypeScript parser gives for a
    /// JavaScript file with types.
    fn add_parsed(&mut self, parsed: Self) {
        for (name, own) in &mut self.own {
            own.deprecation = parsed.own.get(name).and_then(|own| own.deprecation.clone());
        }
        for edge in &mut self.edges {
            if let Some(other) = parsed.edges.iter().find(|other| other.start == edge.start) {
                edge.names.clone_from(&other.names);
                edge.has_default = other.has_default;
                edge.has_namespace = other.has_namespace;
            }
        }
        self.surface = parsed.surface;
        self.deprecation = parsed.deprecation;
        self.jsdoc_types = parsed.jsdoc_types;
    }

    fn star_infos(
        &self,
        imports: &ImportContext,
    ) -> impl Iterator<Item = (Option<Arc<Self>>, bool)> {
        self.stars.iter().filter_map(move |star| {
            let path = star.target.path(&self.path, imports)?;
            Some((imports.module_info_at(&path), star.is_type_only))
        })
    }

    /// What the file imports, by the path that it leads to.
    pub fn edges_by_path(&self, imports: &ImportContext) -> Vec<(Arc<str>, Vec<&Edge>)> {
        group_by_path(&self.edges, &self.path, imports)
    }

    /// Paths of the files behind `export * from` that the original can read.
    pub fn star_paths(&self, imports: &ImportContext) -> Vec<String> {
        self.star_infos(imports).filter_map(|(info, _)| Some(info?.path.clone())).collect()
    }

    /// Whether the file exports anything.
    pub fn has_exports(&self, imports: &ImportContext) -> bool {
        self.has_any(imports, &mut FxHashSet::default())
    }

    fn has_any(&self, imports: &ImportContext, seen: &mut FxHashSet<String>) -> bool {
        !self.own.is_empty()
            || !self.reexports.is_empty()
            || (seen.insert(self.path.clone())
                && self
                    .star_infos(imports)
                    .filter_map(|(info, _)| info)
                    .any(|info| info.has_any(imports, seen)))
    }

    /// Whether the file exports a name.
    pub fn has(&self, name: &str, imports: &ImportContext) -> bool {
        self.has_name(name, imports, &mut FxHashSet::default())
    }

    fn has_name(&self, name: &str, imports: &ImportContext, seen: &mut FxHashSet<String>) -> bool {
        self.own.contains_key(name)
            || self.reexports.contains_key(name)
            || (seen.insert(self.path.clone())
                && name != "default"
                && self
                    .star_infos(imports)
                    .filter_map(|(info, _)| info)
                    .any(|info| info.has_name(name, imports, seen)))
    }

    /// Whether an `export` statement of the file names it.
    pub fn has_explicit(&self, name: &str) -> bool {
        self.own.get(name).is_some_and(|own| !own.is_inferred)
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
        if let Some(link) = self.reexports.get(name) {
            let Some(info) = imports.module_info_of(&link.target, &self.path) else {
                return Export::Unknown;
            };
            return info.find(&link.local, imports, seen);
        }
        if name == "default" {
            return Export::Missing;
        }
        let infos = self.star_infos(imports).filter_map(|(info, _)| info);
        for info in infos.filter(|info| info.path != self.path) {
            let found = info.find(name, imports, seen);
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
        if let Some(link) = self.reexports.get(name) {
            let Some(info) = imports.module_info_of(&link.target, &self.path) else {
                return Ok(());
            };
            return info.follow(&link.local, imports, seen).map_err(|mut paths| {
                paths.insert(0, self.path.clone());
                paths
            });
        }
        if name != "default" {
            for (info, _) in self.star_infos(imports) {
                // Nobody knows what such a file exports
                let Some(info) = info else { return Ok(()) };
                if info.path != self.path && info.follow(name, imports, seen).is_ok() {
                    return Ok(());
                }
            }
        }
        not_here()
    }

    /// The names that `export *` takes from the file, each once.
    pub fn names(&self, imports: &ImportContext) -> Vec<String> {
        let mut names = indexmap::IndexSet::new();
        self.collect_names(imports, &mut names, &mut FxHashSet::default());
        names.into_iter().collect()
    }

    fn collect_names(
        &self,
        imports: &ImportContext,
        names: &mut indexmap::IndexSet<String>,
        seen: &mut FxHashSet<String>,
    ) {
        if !seen.insert(self.path.clone()) {
            return;
        }
        // `export *` leaves the default export out
        let own = self.own.keys().chain(self.reexports.keys());
        names.extend(own.filter(|name| *name != "default").cloned());
        for info in self.star_infos(imports).filter_map(|(info, _)| info) {
            info.collect_names(imports, names, seen);
        }
    }

    /// What an exported name can be used as.
    ///
    /// @param `is_type_only` - Whether an `export type` leads to the file.
    pub fn kind(&self, name: &str, is_type_only: bool, imports: &ImportContext) -> KindOf {
        self.find_kind(name, is_type_only, imports, &mut FxHashSet::default())
    }

    fn find_kind(
        &self,
        name: &str,
        is_type_only: bool,
        imports: &ImportContext,
        seen: &mut FxHashSet<(String, String, bool)>,
    ) -> KindOf {
        if !seen.insert((self.path.clone(), name.to_string(), is_type_only)) {
            return KindOf::Nothing;
        }
        if let Some(own) = self.own.get(name) {
            let is_type_only = is_type_only || own.is_type_only;
            if let Some(alias) = &own.alias {
                return self.kind_of_link(alias, is_type_only, imports, seen);
            }
            return match (is_type_only, own.kind) {
                (false, kind) => KindOf::Known(kind),
                (true, Kind::Value) => KindOf::Nothing,
                (true, _) => KindOf::Known(Kind::Type),
            };
        }
        if let Some(link) = self.reexports.get(name) {
            return self.kind_of_link(link, is_type_only, imports, seen);
        }
        if name == "default" {
            return KindOf::Nothing;
        }
        let mut found = KindOf::Nothing;
        for (info, is_star_type_only) in self.star_infos(imports) {
            let Some(info) = info else { continue };
            let next = info.find_kind(name, is_type_only || is_star_type_only, imports, seen);
            found = match (found, next) {
                (KindOf::Nothing, kind) | (kind, KindOf::Nothing) => kind,
                (a, b) => {
                    // Next to a known kind, an unknown one counts as a value
                    let known = |kind: KindOf| match kind {
                        KindOf::Known(kind) => kind,
                        _ => Kind::Value,
                    };
                    KindOf::Known(known(a).union(known(b)))
                }
            };
        }
        found
    }

    fn kind_of_link(
        &self,
        link: &Link,
        is_type_only: bool,
        imports: &ImportContext,
        seen: &mut FxHashSet<(String, String, bool)>,
    ) -> KindOf {
        let is_type_only = is_type_only || link.is_type_only;
        let info = imports.module_info_of(&link.target, &self.path);
        match info.filter(|info| info.has(&link.local, imports)) {
            Some(info) => info.find_kind(&link.local, is_type_only, imports, seen),
            None if is_type_only => KindOf::Known(Kind::Type),
            None => KindOf::Unknown,
        }
    }

    /// Whether an exported name can exist when the program runs.
    pub fn may_be_value(&self, name: &str, imports: &ImportContext) -> bool {
        match self.kind(name, false, imports) {
            KindOf::Unknown => true,
            KindOf::Known(kind) if kind.has_value() => true,
            _ => self.may_reach_unknown(name, imports, &mut Seen::default()),
        }
    }

    /// Whether a file that the original does not read could export the name.
    fn may_reach_unknown(&self, name: &str, imports: &ImportContext, seen: &mut Seen) -> bool {
        if !seen.insert((self.path.clone(), name.to_string())) {
            return false;
        }
        let follow = |link: &Link, seen: &mut Seen| {
            !link.is_type_only
                && imports
                    .module_info_of(&link.target, &self.path)
                    .is_none_or(|info| info.may_reach_unknown(&link.local, imports, seen))
        };
        if let Some(own) = self.own.get(name) {
            return !own.is_type_only
                && own.alias.as_ref().is_some_and(|alias| follow(alias, seen));
        }
        if let Some(link) = self.reexports.get(name) {
            return follow(link, seen);
        }
        name != "default"
            && self.star_infos(imports).filter(|(_, is_type_only)| !is_type_only).any(
                |(info, _)| info.is_none_or(|info| info.may_reach_unknown(name, imports, seen)),
            )
    }

    /// Whether a comment declares a type of this name. JavaScript files have no other types.
    pub fn may_have_jsdoc_type(&self, name: &str) -> bool {
        self.jsdoc_types.as_ref().is_none_or(|types| types.contains(name))
    }
}
