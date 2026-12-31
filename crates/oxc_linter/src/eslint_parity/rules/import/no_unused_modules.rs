use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;

use oxc_ast::{
    AstKind,
    ast::{
        BindingPattern, Declaration, ExportDefaultDeclarationKind, ExportSpecifier, Expression,
        ImportDeclarationSpecifier, Statement, StringLiteral,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        import::Original,
        import_file::ImportContext,
        import_module::{for_each_name, name_of},
        import_module_info::{Kind, KindOf},
        import_statements::NamedExport,
        import_usage::{Key, Usage, is_in_node_modules},
        node_path::{dirname, join},
        scope_manager::{Definition, DefinitionKind},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoUnusedModules(Box<UnusedModulesRule>);

/// The body of the rule. `rules/import_x/no_unused_modules.rs` runs it too.
#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct UnusedModulesRule {
    /// Files, folders or glob patterns of the files that may use an export. The default is the
    /// folder where Oxlint runs.
    src: Option<Vec<String>>,
    /// Files, folders or glob patterns of files whose exports nobody has to use.
    ignore_exports: Vec<String>,
    /// Report files without any export.
    missing_exports: bool,
    /// Report exports that no other file uses.
    unused_exports: bool,
    /// Leave exports of types alone.
    ignore_unused_type_exports: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports exports that no other file uses, and files without exports.
    ///
    /// The rule does nothing until the options turn on `unusedExports` or `missingExports`.
    ///
    /// ### Why is this bad?
    ///
    /// An export without a use is code that nobody needs any more, or a mistake in another file.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule with `{ "unusedExports": true }`:
    /// ```js
    /// // No other file imports this
    /// export const a = 1;
    /// ```
    ///
    /// Examples of **correct** code for this rule with `{ "missingExports": true }`:
    /// ```js
    /// export const a = 1;
    /// ```
    NoUnusedModules,
    import,
    restriction,
    config = UnusedModulesRule,
    version = "1.100.0",
    short_description = "Disallow exports that no other file uses.",
);

impl Rule for NoUnusedModules {
    fn from_configuration(value: Value) -> Result<Self, serde_json::Error> {
        UnusedModulesRule::new(value).map(|rule| Self(Box::new(rule)))
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::Import);
    }
}

impl UnusedModulesRule {
    /// # Errors
    /// Returns an error for options of the wrong type.
    pub fn new(value: Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    pub fn run(&self, ctx: &LintContext, original: Original) {
        let imports = ImportContext::new(ctx, original);
        let usage =
            self.unused_exports.then(|| imports.usage(self.src.as_deref(), &self.ignore_exports));
        let usage = usage.as_ref().and_then(|usage| usage.get());
        if usage.is_some_and(|usage| usage.ignored.contains(imports.path())) {
            return;
        }
        if let Some(usage) = usage
            && usage.files.contains(imports.path())
            && !is_entry_of_package(&imports)
        {
            self.check_exports(usage, &imports);
        }
        // One original has nothing to say about a file with only types if those do not matter
        let is_skipped = original == Original::ImportX && self.ignore_unused_type_exports;
        if self.missing_exports && !is_skipped && !has_exports(usage, &imports) {
            let program = ctx.nodes().program();
            let first = program.directives.first().map(|directive| directive.span);
            let first = first.or_else(|| program.body.first().map(GetSpan::span));
            ctx.diagnostic(
                OxcDiagnostic::warn("No exports found").with_label(first.unwrap_or(program.span)),
            );
        }
    }

    fn check_exports(&self, usage: &Usage, imports: &ImportContext) {
        let ctx = imports.ctx;
        let is_import_x = imports.original == Original::ImportX;
        let file = imports.path();
        // `import * as a` can use any export, and `export *` any but the default one
        if usage.is_used(file, &Key::Namespace) {
            return;
        }
        let has_star = usage.is_used(file, &Key::Star);
        let check = |span: Span, name: &str, is_type: bool, is_default: bool| {
            if (is_type && self.ignore_unused_type_exports)
                || (has_star && !is_default)
                || usage.is_used(file, &Key::new(name))
            {
                return;
            }
            ctx.diagnostic(
                OxcDiagnostic::warn(format!(
                    "exported declaration '{name}' not used within other modules"
                ))
                .with_label(span),
            );
        };
        for node in ctx.nodes().iter() {
            let is_outside = || is_import_x && !is_export_of_file(node.id(), ctx);
            match node.kind() {
                AstKind::ExportDefaultDeclaration(export) if !is_outside() => {
                    let is_type = is_import_x
                        && matches!(
                            export.declaration,
                            ExportDefaultDeclarationKind::TSInterfaceDeclaration(_)
                        );
                    check(export.span, "default", is_type, true);
                }
                AstKind::ExportAllDeclaration(export) if is_import_x && !is_outside() => {
                    if let Some(name) = export.exported.as_ref().map(name_of) {
                        let is_type = export.export_kind.is_type();
                        check(export.span, &name, is_type, name == "default");
                    }
                }
                kind => {
                    let Some(export) = NamedExport::new(kind).filter(|_| !is_outside()) else {
                        continue;
                    };
                    for specifier in export.specifiers {
                        let name = name_of(&specifier.exported);
                        let is_type = is_import_x
                            && (export.is_type
                                || specifier.export_kind.is_type()
                                || self.is_type_name(specifier, export.source, imports));
                        // One original forgets that `{ a as default }` is the default export
                        check(specifier.span, &name, is_type, is_import_x && name == "default");
                    }
                    if let Some(declaration) = export.declaration {
                        for_each_declared(declaration, imports.original, &mut |name, is_type| {
                            check(export.span, name, is_type, false);
                        });
                    }
                }
            }
        }
    }

    /// Whether `a` in `export { a }` is a type, although the export does not say so.
    fn is_type_name(
        &self,
        specifier: &ExportSpecifier,
        source: Option<&StringLiteral>,
        imports: &ImportContext,
    ) -> bool {
        if !self.ignore_unused_type_exports {
            return false;
        }
        let name = name_of(&specifier.local);
        if let Some(source) = source {
            return leads_to_type(source, &name, imports);
        }
        let manager = imports.ctx.scope_manager();
        let scope = manager.scope_of(specifier.node_id(), imports.ctx);
        manager.variable_in(scope, &name).is_some_and(|variable| {
            let definitions = &manager.variables[variable].defs;
            !definitions.is_empty() && definitions.iter().all(|it| is_type(it, imports))
        })
    }
}

/// Whether a declaration or an import only gives a type.
fn is_type(definition: &Definition, imports: &ImportContext) -> bool {
    let nodes = imports.ctx.nodes();
    if definition.kind == DefinitionKind::Type {
        return matches!(
            nodes.kind(definition.node),
            AstKind::TSInterfaceDeclaration(_) | AstKind::TSTypeAliasDeclaration(_)
        );
    }
    let node = definition.node;
    let (name, is_inline_type) = match nodes.kind(node) {
        AstKind::TSImportEqualsDeclaration(import) => return import.import_kind.is_type(),
        AstKind::ImportDefaultSpecifier(_) => ("default".to_string(), false),
        AstKind::ImportSpecifier(specifier) => {
            (name_of(&specifier.imported), specifier.import_kind.is_type())
        }
        AstKind::ImportNamespaceSpecifier(_) => (String::new(), false),
        _ => return false,
    };
    let AstKind::ImportDeclaration(import) = nodes.parent_kind(node) else { return false };
    let is_namespace = matches!(nodes.kind(node), AstKind::ImportNamespaceSpecifier(_));
    let has_only_types = || {
        import.specifiers.iter().flatten().all(|specifier| {
            matches!(specifier, ImportDeclarationSpecifier::ImportSpecifier(it)
                if it.import_kind.is_type())
        })
    };
    import.import_kind.is_type()
        || is_inline_type
        || has_only_types()
        || (!is_namespace && leads_to_type(&import.source, &name, imports))
}

/// Whether another file exports a type of this name, and no value.
fn leads_to_type(source: &StringLiteral, name: &str, imports: &ImportContext) -> bool {
    let specifier = source.value.as_str().unwrap_or_default();
    let resolved = imports.resolve(specifier);
    let info = resolved.path().and_then(|path| imports.module_info_at(path));
    info.is_some_and(|info| {
        info.kind(name, false, imports) == KindOf::Known(Kind::Type)
            && !info.may_be_value(name, imports)
    })
}

/// Whether an export belongs to the file, and not to a namespace in it.
fn is_export_of_file(statement: NodeId, ctx: &LintContext) -> bool {
    let nodes = ctx.nodes();
    let block = nodes.parent_node(statement);
    if !matches!(block.kind(), AstKind::TSModuleBlock(_)) {
        return true;
    }
    // `export = A` makes the members of `namespace A` exports of the file
    let namespace = nodes.parent_node(block.id());
    let AstKind::TSNamespaceDeclaration(declaration) = namespace.kind() else { return false };
    matches!(nodes.parent_kind(namespace.id()), AstKind::Program(_))
        && nodes.program().body.iter().any(|statement| {
            matches!(statement, Statement::TSExportAssignment(export)
                if matches!(export.expression.without_parentheses(), Expression::Identifier(name)
                    if name.name == declaration.id.name))
        })
}

/// Whether the file exports anything, apart from `export * from` in one of the originals.
fn has_exports(usage: Option<&Usage>, imports: &ImportContext) -> bool {
    let is_import_x = imports.original == Original::ImportX;
    let has_export = |statement: &Statement| match statement {
        Statement::ExportDefaultDeclaration(_) => true,
        Statement::ExportAllDeclaration(_) => is_import_x,
        Statement::ExportNamedDeclaration(export) => !export.specifiers.is_empty(),
        Statement::ExportFromDeclaration(export) => !export.specifiers.is_empty(),
        Statement::ExportDeclaration(export) => {
            let mut has_name = false;
            for_each_declared(&export.declaration, imports.original, &mut |_, _| has_name = true);
            has_name
        }
        _ => false,
    };
    let body = &imports.ctx.nodes().program().body;
    body.iter().any(has_export)
        || usage.is_some_and(|usage| body.iter().any(|it| imports_itself(it, usage, imports)))
}

/// Whether the statement takes a name from the linted file itself.
///
/// The originals then note the name as one of its exports, but only if the file on disk does not
/// have the import yet.
fn imports_itself(statement: &Statement, usage: &Usage, imports: &ImportContext) -> bool {
    let (source, names): (&StringLiteral, Vec<Key>) = match statement {
        Statement::ExportFromDeclaration(export) => {
            let names = export.specifiers.iter().map(|it| Key::new(&name_of(&it.local)));
            (&export.source, names.collect())
        }
        Statement::ImportDeclaration(import) => {
            let names = import.specifiers.iter().flatten().filter_map(|it| match it {
                ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => Some(Key::Default),
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) => None,
                ImportDeclarationSpecifier::ImportSpecifier(it) => Some(match imports.original {
                    Original::Import => Key::Name(name_of(&it.imported)),
                    Original::ImportX => Key::new(&name_of(&it.imported)),
                }),
            });
            (&import.source, names.collect())
        }
        _ => return false,
    };
    let file = imports.path();
    let resolved = imports.resolve(source.value.as_str().unwrap_or_default());
    resolved.path() == Some(file)
        && !is_in_node_modules(file)
        && names.iter().any(|name| {
            !usage
                .takes(file, |path, other| other == name && (path == file || *name != Key::Default))
        })
}

/// Calls a function for each name that `export` in front of a declaration exports, and whether it
/// is a type. Neither original knows namespaces and functions without a body.
fn for_each_declared(
    declaration: &Declaration,
    original: Original,
    call: &mut impl FnMut(&str, bool),
) {
    match declaration {
        Declaration::FunctionDeclaration(function) if function.body.is_some() => {
            call(function.id.as_ref().map_or("", |id| id.name.as_str()), false);
        }
        Declaration::ClassDeclaration(class) => {
            call(class.id.as_ref().map_or("", |id| id.name.as_str()), false);
        }
        Declaration::TSInterfaceDeclaration(it) => call(&it.id.name, true),
        Declaration::TSTypeAliasDeclaration(it) => call(&it.id.name, true),
        Declaration::TSEnumDeclaration(it) => call(&it.id.name, true),
        Declaration::VariableDeclaration(declaration) => {
            for declarator in &declaration.declarations {
                let BindingPattern::ArrayPattern(array) = &declarator.id else {
                    for_each_name(&declarator.id, &mut |name| call(&name.name, false));
                    continue;
                };
                let elements = array.elements.iter().filter_map(|it| it.as_binding_pattern());
                for element in elements {
                    match element {
                        BindingPattern::BindingIdentifier(name) => call(&name.name, false),
                        // This original takes every element for a name
                        _ if original == Original::Import => call("undefined", false),
                        _ => {}
                    }
                }
                if array.rest.is_some() && original == Original::Import {
                    call("undefined", false);
                }
            }
        }
        _ => {}
    }
}

/// Whether `bin`, `browser` or `main` in `package.json` names the file.
fn is_entry_of_package(imports: &ImportContext) -> bool {
    let file = imports.path();
    let Some((package, manifest)) = imports.settings.read_package_up(file) else { return false };
    let Ok(package) = package.as_ref() else { return false };
    if package.get("private") == Some(&Value::Bool(true)) {
        return false;
    }
    let folder = dirname(&manifest);
    let is_file = |value: &Value| value.as_str().is_some_and(|path| join(folder, path) == file);
    let has_file = |field: &str| match package.get(field) {
        Some(Value::Object(paths)) => paths.values().any(is_file),
        Some(Value::Array(paths)) => paths.iter().any(is_file),
        Some(path) => is_file(path),
        None => false,
    };
    has_file("bin") || has_file("browser") || package.get("main").is_some_and(is_file)
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnusedModules>();
}
