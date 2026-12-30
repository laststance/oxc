use std::sync::Arc;

use indexmap::{IndexMap, IndexSet};
use rustc_hash::FxBuildHasher;

use oxc_ast::{
    AstKind,
    ast::{
        Declaration, ExportAllDeclaration, ExportDefaultDeclarationKind, Function,
        ModuleExportName, TSNamespaceDeclarationBody,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        import::{Original, json_string},
        import_export_map::name_of_declaration,
        import_exported::Module,
        import_file::ImportContext,
        import_module::{for_each_name, name_of},
        import_module_info::{Kind, KindOf, ModuleInfo, kind_of},
        import_statements::{NamedExport, is_type_only_namespace},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct Export;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports two exports of one name, and `export *` from a module without named exports.
    ///
    /// ### Why is this bad?
    ///
    /// Two exports of one name are an error in JavaScript. With `export *`, the name silently goes
    /// missing.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// export const a = 1;
    /// export { b as a } from "b";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// export const a = 1;
    /// export { b } from "b";
    /// ```
    Export,
    import,
    correctness,
    version = "1.100.0",
    short_description = "Disallow two exports of one name.",
);

impl Rule for Export {
    fn run_once(&self, ctx: &LintContext) {
        check(ctx, Original::Import);
    }
}

/// The kind of statement that an export belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Syntax {
    Namespace,
    Function,
    /// A function without a body, which TypeScript has for overloads and in `declare`.
    DeclareFunction,
    Class,
    Enum,
    Interface,
    Specifier,
    /// `export * as a from "a"`
    NamedStar,
    Other,
}

/// One export of a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Item {
    span: Span,
    syntax: Syntax,
    /// What `export default` exports. The original does not take it for `syntax`.
    default: Option<Syntax>,
    is_star: bool,
}

impl Item {
    fn new(span: Span, syntax: Syntax) -> Self {
        Self { span, syntax, default: None, is_star: false }
    }

    fn declared(&self) -> Syntax {
        self.default.unwrap_or(self.syntax)
    }
}

type Items = IndexSet<Item, FxBuildHasher>;

/// Exports by the module or namespace that they are in, and by name.
type Exports<T> = IndexMap<(String, String), T, FxBuildHasher>;

/// The body of the rule. `rules/import_x/export.rs` runs it too.
pub fn check(ctx: &LintContext, original: Original) {
    match original {
        Original::Import => check_import(ctx),
        Original::ImportX => check_import_x(ctx),
    }
}

fn check_import(ctx: &LintContext) {
    let imports = ImportContext::new(ctx, Original::Import);
    // Types and values have separate names
    let mut exports: Exports<[Items; 2]> = IndexMap::default();
    for_each_export(ctx, &mut |export| {
        let parent = block_of(export.statement, ctx);
        let mut add = |name: &str, is_type: bool, item: Item| {
            let key = (parent.map_or_default(|it| it.index().to_string()), name.into());
            exports.entry(key).or_default()[usize::from(is_type)].insert(item);
        };
        match export.what {
            What::Named { name, item, declaration, .. } => {
                // The original finds no name in `namespace A.B {}`
                if matches!(declaration, Some(Declaration::TSNamespaceDeclaration(namespace))
                    if matches!(namespace.body, TSNamespaceDeclarationBody::TSNamespaceDeclaration(_)))
                {
                    return;
                }
                let is_type = declaration.is_some_and(|it| kind_of(it) == Kind::Type);
                add(name, is_type, item);
            }
            What::Star(star) => {
                // `export * as a` cannot clash, but the original misses the name in quotes
                if matches!(&star.exported, Some(name)
                    if !matches!(name, ModuleExportName::StringLiteral(_)))
                {
                    return;
                }
                let Some(Module::Import(module)) = imports.module_without_error(&star.source)
                else {
                    return;
                };
                let mut has_names = false;
                module.for_each(&imports, &mut |name| {
                    if name != "default" {
                        has_names = true;
                        add(name, false, star_item(star));
                    }
                });
                if !has_names {
                    report_empty(star, ctx);
                }
            }
        }
    });
    for ((_, name), spaces) in exports {
        for mut items in spaces {
            items.retain(|item| item.declared() != Syntax::DeclareFunction);
            report_clashes(&name, &items, Original::Import, &mut Items::default(), ctx);
        }
    }
}

/// The exports of one name. TypeScript lets a type and a value share it.
#[derive(Default)]
struct Named {
    values: Items,
    types: Items,
    stars: Vec<(Item, bool, Arc<ModuleInfo>)>,
    /// Namespaces that only hold types. They merge with everything but `export * as a`.
    type_namespaces: Vec<Item>,
}

fn check_import_x(ctx: &LintContext) {
    let imports = ImportContext::new(ctx, Original::ImportX);
    let mut exports: Exports<Named> = IndexMap::default();
    for_each_export(ctx, &mut |export| {
        let parent = block_of(export.statement, ctx)
            .map_or("root".to_string(), |block| namespace_key(ctx.nodes().parent_id(block), ctx));
        let key = |name: &str| (parent.clone(), name.to_string());
        match export.what {
            What::Named { name, item, declaration, is_type } => match declaration {
                Some(Declaration::TSNamespaceDeclaration(namespace))
                    if is_type_only_namespace(namespace) =>
                {
                    exports.entry(key(name)).or_default().type_namespaces.push(item);
                }
                declaration => {
                    let is_type = declaration.map_or(is_type, |it| kind_of(it) == Kind::Type);
                    let named = exports.entry(key(name)).or_default();
                    if is_type { &mut named.types } else { &mut named.values }.insert(item);
                }
            },
            What::Star(star) => {
                if let Some(name) = &star.exported {
                    let item = Item::new(name.span(), Syntax::NamedStar);
                    exports.entry(key(&name_of(name))).or_default().values.insert(item);
                    return;
                }
                let Some(Module::ImportX(module)) = imports.module_without_error(&star.source)
                else {
                    return;
                };
                let mut names = module.names(&imports);
                names.retain(|name| name != "default");
                for name in &names {
                    let is_type = star.export_kind.is_type();
                    let named = exports.entry(key(name)).or_default();
                    named.stars.push((star_item(star), is_type, Arc::clone(&module)));
                }
                if names.is_empty() {
                    report_empty(star, ctx);
                }
            }
        }
    });
    for ((_, name), mut named) in exports {
        named.place(&name, &imports);
        // An export in both spaces is still one export
        let mut reported = Items::default();
        for mut items in [named.values, named.types] {
            remove_overloads(&mut items);
            keep_first(&mut items, Syntax::Interface);
            report_clashes(&name, &items, Original::ImportX, &mut reported, ctx);
        }
    }
}

impl Named {
    /// Puts each export into the space of types, of values, or both.
    fn place(&mut self, name: &str, imports: &ImportContext) {
        if self.stars.len() + self.values.len() + self.types.len() > 1 {
            for (item, is_type_only, module) in &self.stars {
                let kind = match module.kind(name, *is_type_only, imports) {
                    KindOf::Nothing => continue,
                    KindOf::Unknown => Kind::Value,
                    KindOf::Known(kind) => kind,
                };
                if kind != Kind::Type {
                    self.values.insert(*item);
                }
                if kind != Kind::Value {
                    self.types.insert(*item);
                }
            }
        }
        // `export * as a` is an import, which cannot share its name even with a type
        if self.values.iter().any(|item| item.syntax == Syntax::NamedStar) {
            self.values.extend(self.type_namespaces.iter().copied());
        }
        // A class is a type as well, and so clashes with one from `export *`
        if self.types.iter().any(|item| item.is_star) {
            let is_both = |item: &&Item| matches!(item.syntax, Syntax::Class | Syntax::Enum);
            self.types.extend(self.values.iter().filter(is_both).copied());
        }
        let is_explicit = |item: &Item| !item.is_star && item.declared() != Syntax::DeclareFunction;
        if self.values.iter().any(is_explicit) {
            let specifiers = self.types.iter().filter(|item| item.syntax == Syntax::Specifier);
            self.values.extend(specifiers.copied());
        }
    }
}

/// Removes the overloads of a function, but keeps one if the function has no body anywhere.
fn remove_overloads(items: &mut Items) {
    if items.iter().any(|item| item.declared() == Syntax::Function) {
        items.retain(|item| item.declared() != Syntax::DeclareFunction);
    } else {
        keep_first(items, Syntax::DeclareFunction);
    }
}

/// Keeps the first of several declarations that TypeScript merges.
fn keep_first(items: &mut Items, syntax: Syntax) {
    let mut is_first = true;
    items.retain(|item| item.declared() != syntax || std::mem::take(&mut is_first));
}

/// Reports all exports of one name, if there is more than one and they do not merge.
fn report_clashes(
    name: &str,
    items: &Items,
    original: Original,
    reported: &mut Items,
    ctx: &LintContext,
) {
    if items.len() <= 1 || is_merged_namespace(items, original) {
        return;
    }
    let has = |syntax: Syntax| items.iter().any(|item| item.syntax == syntax);
    let can_merge = has(Syntax::Enum)
        || has(Syntax::Class)
        || has(Syntax::Function)
        || has(Syntax::DeclareFunction);
    for item in items {
        // The namespace is right here, the others are too many
        if (item.syntax == Syntax::Namespace && can_merge) || !reported.insert(*item) {
            continue;
        }
        let message = if name == "default" {
            "Multiple default exports.".to_string()
        } else {
            format!("Multiple exports of name '{name}'.")
        };
        ctx.diagnostic(OxcDiagnostic::warn(message).with_label(item.span));
    }
}

/// Whether the exports are namespaces and what TypeScript merges with them.
fn is_merged_namespace(items: &Items, original: Original) -> bool {
    let has = |syntax: Syntax| items.iter().any(|item| item.syntax == syntax);
    let count = |syntax: Syntax| items.iter().filter(|item| item.syntax == syntax).count();
    let only = |allowed: &[Syntax]| {
        items.iter().all(|item| item.syntax == Syntax::Namespace || allowed.contains(&item.syntax))
    };
    if !has(Syntax::Namespace) {
        return false;
    }
    let is_one_function = original == Original::Import || count(Syntax::Function) <= 1;
    let others = items.len() - count(Syntax::Namespace);
    others == 0
        || (only(&[Syntax::Function, Syntax::DeclareFunction]) && is_one_function)
        || (others == 1 && (only(&[Syntax::Class]) || only(&[Syntax::Enum])))
}

/// An export with the statement that it is in.
struct Found<'n, 'a> {
    statement: NodeId,
    what: What<'n, 'a>,
}

enum What<'n, 'a> {
    Named {
        name: &'n str,
        item: Item,
        declaration: Option<&'a Declaration<'a>>,
        /// `export type { a }`
        is_type: bool,
    },
    Star(&'a ExportAllDeclaration<'a>),
}

fn for_each_export<'a>(ctx: &LintContext<'a>, call: &mut impl FnMut(Found<'_, 'a>)) {
    for node in ctx.nodes().iter() {
        let statement = node.id();
        match node.kind() {
            AstKind::ExportDefaultDeclaration(export) => {
                let default = match &export.declaration {
                    ExportDefaultDeclarationKind::FunctionDeclaration(it) => syntax_of(it),
                    ExportDefaultDeclarationKind::ClassDeclaration(_) => Syntax::Class,
                    ExportDefaultDeclarationKind::TSInterfaceDeclaration(_) => Syntax::Interface,
                    _ => Syntax::Other,
                };
                let item = Item { default: Some(default), ..Item::new(export.span, Syntax::Other) };
                let what = What::Named { name: "default", item, declaration: None, is_type: false };
                call(Found { statement, what });
            }
            AstKind::ExportAllDeclaration(export) => {
                call(Found { statement, what: What::Star(export) });
            }
            kind => {
                let Some(export) = NamedExport::new(kind) else { continue };
                for specifier in export.specifiers {
                    let item = Item::new(specifier.exported.span(), Syntax::Specifier);
                    let what = What::Named {
                        name: &name_of(&specifier.exported),
                        item,
                        declaration: None,
                        is_type: specifier.export_kind.is_type() || export.is_type,
                    };
                    call(Found { statement, what });
                }
                if let Some(declaration) = export.declaration {
                    for_each_declared(declaration, &mut |name, span, syntax| {
                        let item = Item::new(span, syntax);
                        let declaration = Some(declaration);
                        let what = What::Named { name, item, declaration, is_type: false };
                        call(Found { statement, what });
                    });
                }
            }
        }
    }
}

fn for_each_declared(declaration: &Declaration, call: &mut impl FnMut(&str, Span, Syntax)) {
    let syntax = match declaration {
        Declaration::VariableDeclaration(declaration) => {
            for declarator in &declaration.declarations {
                for_each_name(&declarator.id, &mut |name| {
                    // In ESTree, the type belongs to the name
                    let end = declarator.type_annotation.as_ref().map_or(0, |it| it.span.end);
                    let is_whole = name.span == declarator.id.span();
                    let end = if is_whole { end.max(name.span.end) } else { name.span.end };
                    let span = Span::new(name.span.start, end);
                    call(&name.name, span, Syntax::Other);
                });
            }
            return;
        }
        Declaration::FunctionDeclaration(function) => syntax_of(function),
        Declaration::ClassDeclaration(_) => Syntax::Class,
        Declaration::TSEnumDeclaration(_) => Syntax::Enum,
        Declaration::TSInterfaceDeclaration(_) => Syntax::Interface,
        Declaration::TSNamespaceDeclaration(namespace) => {
            // `namespace A.B {}` declares `A` here, and its name is all of `A.B`
            let mut last = namespace.as_ref();
            while let TSNamespaceDeclarationBody::TSNamespaceDeclaration(inner) = &last.body {
                last = inner;
            }
            let span = Span::new(namespace.id.span.start, last.id.span.end);
            call(&namespace.id.name, span, Syntax::Namespace);
            return;
        }
        _ => Syntax::Other,
    };
    if let (Some(name), Some(span)) = (name_of_declaration(declaration), id_span(declaration)) {
        call(name, span, syntax);
    }
}

fn syntax_of(function: &Function) -> Syntax {
    if function.body.is_some() { Syntax::Function } else { Syntax::DeclareFunction }
}

/// Place of the name of a declaration.
fn id_span(declaration: &Declaration) -> Option<Span> {
    Some(match declaration {
        Declaration::FunctionDeclaration(it) => it.id.as_ref()?.span,
        Declaration::ClassDeclaration(it) => it.id.as_ref()?.span,
        Declaration::TSTypeAliasDeclaration(it) => it.id.span,
        Declaration::TSInterfaceDeclaration(it) => it.id.span,
        Declaration::TSEnumDeclaration(it) => it.id.span,
        Declaration::TSImportEqualsDeclaration(it) => it.id.span,
        Declaration::TSExternalModuleDeclaration(it) => it.id.span,
        _ => return None,
    })
}

fn star_item(star: &ExportAllDeclaration) -> Item {
    Item { is_star: true, ..Item::new(star.span, Syntax::Other) }
}

fn report_empty(star: &ExportAllDeclaration, ctx: &LintContext) {
    let module = star.source.value.as_str().unwrap_or_default();
    ctx.diagnostic(
        OxcDiagnostic::warn(format!("No named exports found in module '{module}'."))
            .with_label(star.source.span),
    );
}

/// The block of the namespace that a statement stands right in.
fn block_of(statement: NodeId, ctx: &LintContext) -> Option<NodeId> {
    let parent = ctx.nodes().parent_node(statement);
    matches!(parent.kind(), AstKind::TSModuleBlock(_)).then(|| parent.id())
}

/// The names of a namespace and of those around it. Blocks with the same key merge.
fn namespace_key(namespace: NodeId, ctx: &LintContext) -> String {
    let name = match ctx.nodes().kind(namespace) {
        AstKind::TSNamespaceDeclaration(namespace) => namespace.id.name.to_string(),
        AstKind::TSExternalModuleDeclaration(module) => {
            json_string(module.id.value.as_str().unwrap_or_default())
        }
        // All of these add to the same scope
        _ => return "declare global".to_string(),
    };
    let mut container = ctx.nodes().parent_node(namespace);
    let is_exported = matches!(container.kind(), AstKind::ExportDeclaration(_));
    if is_exported {
        container = ctx.nodes().parent_node(container.id());
    }
    let scope = match container.kind() {
        // The `A` of `namespace A.B {}`
        AstKind::TSNamespaceDeclaration(_) => namespace_key(container.id(), ctx),
        AstKind::TSModuleBlock(block) => {
            let scope = namespace_key(ctx.nodes().parent_id(container.id()), ctx);
            // Without `export`, the namespace only counts in its own block
            if is_exported { scope } else { format!("{scope}#{}", block.span.start) }
        }
        _ => "root".to_string(),
    };
    format!("{scope}/{name}")
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<Export>();
}
