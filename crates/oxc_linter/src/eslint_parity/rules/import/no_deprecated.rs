use oxc_ast::{
    AstKind,
    ast::{ImportDeclaration, ImportDeclarationSpecifier, ModuleExportName, PropertyKey},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        import::{Original, declared_scope, declared_scope_of_tag, declared_variable},
        import_exported::{Exported, Module},
        import_file::ImportContext,
        import_member::{Member, TagMember, is_in_closing_tag, is_opening_tag, parent_of},
        import_module::name_of,
        scope_manager::ScopeKind,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoDeprecated;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports an import, and each use of it, if a comment in the other module marks it with
    /// `@deprecated`.
    ///
    /// ### Why is this bad?
    ///
    /// The author of the module plans to remove it, so the code breaks with a later version.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// // a.js: /** @deprecated use b */ export const a = 1;
    /// import { a } from "./a";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// // a.js: export const b = 1;
    /// import { b } from "./a";
    /// ```
    NoDeprecated,
    import,
    suspicious,
    version = "1.100.0",
    short_description = "Disallow imports that their module marks as deprecated.",
);

impl Rule for NoDeprecated {
    fn run_once(&self, ctx: &LintContext) {
        check(ctx, Original::Import);
    }
}

/// The body of the rule. `rules/import_x/no_deprecated.rs` runs it too.
pub fn check(ctx: &LintContext, original: Original) {
    let imports = ImportContext::new(ctx, original);
    let mut visit = Visit { imports, deprecated: vec![], namespaces: vec![] };
    for node in ctx.nodes().iter() {
        if let AstKind::ImportDeclaration(import) = node.kind()
            && matches!(ctx.nodes().parent_kind(node.id()), AstKind::Program(_))
        {
            visit.visit_import(import);
        }
    }
    if visit.deprecated.is_empty() && visit.namespaces.is_empty() {
        return;
    }
    for node in ctx.nodes().iter() {
        if let Some(member) = Member::new(node, ctx) {
            visit.visit_member(member);
        } else if let Some(member) = TagMember::new(node) {
            visit.visit_tag(member);
        } else {
            visit.visit_name(node);
        }
    }
}

struct Visit<'c, 'a> {
    imports: ImportContext<'c, 'a>,
    /// Names of imports with what the comment says.
    deprecated: Vec<(&'a str, String)>,
    /// Names in the file that stand for a module.
    namespaces: Vec<(&'a str, Module)>,
}

impl<'a> Visit<'_, 'a> {
    fn is_import_x(&self) -> bool {
        self.imports.original == Original::ImportX
    }

    fn report(&self, description: &str, span: Span) {
        let message = match (description, self.imports.original) {
            ("", Original::Import) => "Deprecated.".to_string(),
            ("", Original::ImportX) => "Deprecated: consider to find an alternative.".to_string(),
            (description, _) => format!("Deprecated: {description}"),
        };
        self.imports.ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
    }

    fn visit_import(&mut self, import: &'a ImportDeclaration<'a>) {
        let Some(specifier) = import.source.value.as_str() else { return };
        let Some(module) = self.imports.module(specifier) else { return };
        if let Some(description) = module.deprecation() {
            self.report(description, import.span);
        }
        let Some(module) = self.imports.module_without_error(&import.source) else { return };
        for specifier in import.specifiers.iter().flatten() {
            let local = specifier.local().name.as_str();
            let name = match specifier {
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) => {
                    if module.has_exports(&self.imports) {
                        self.namespaces.push((local, module.clone()));
                    }
                    continue;
                }
                ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => "default".to_string(),
                ImportDeclarationSpecifier::ImportSpecifier(specifier) => {
                    // One original does not read a name in quotes
                    if matches!(specifier.imported, ModuleExportName::StringLiteral(_))
                        && !self.is_import_x()
                    {
                        continue;
                    }
                    name_of(&specifier.imported)
                }
            };
            let exported = module.get(&name, &self.imports);
            if let Some(namespace) = exported.namespace(&self.imports) {
                self.namespaces.push((local, namespace));
            }
            if let Some(description) = exported.deprecation() {
                self.report(description, specifier.span());
                self.deprecated.push((local, description.to_string()));
            }
        }
    }

    fn deprecation_of(&self, name: &str) -> Option<&str> {
        let found = self.deprecated.iter().rfind(|(known, _)| *known == name)?;
        Some(found.1.as_str())
    }

    /// Whether the name at a place means the import.
    fn is_import(&self, name: &str, node: NodeId, identifier: NodeId) -> bool {
        let ctx = self.imports.ctx;
        let scope = if self.is_import_x() {
            let manager = ctx.scope_manager();
            declared_variable(ctx, identifier)
                .map(|variable| manager.scopes[manager.variables[variable].scope].kind)
        } else {
            declared_scope(ctx, name, node)
        };
        scope == Some(ScopeKind::Module)
    }

    /// Checks an `Identifier` of ESTree.
    fn visit_name(&self, node: &AstNode<'a>) {
        let ctx = self.imports.ctx;
        let name = match node.kind() {
            AstKind::IdentifierReference(name) => name.name.as_str(),
            AstKind::BindingIdentifier(name) => name.name.as_str(),
            AstKind::IdentifierName(name) => name.name.as_str(),
            AstKind::LabelIdentifier(name) => name.name.as_str(),
            _ => return,
        };
        let Some(description) = self.deprecation_of(name) else { return };
        let parent = parent_of(node.id(), ctx);
        let is_skipped = match parent.kind() {
            // `visit_member` looks at these
            AstKind::StaticMemberExpression(member) => member.property.span == node.span(),
            AstKind::ComputedMemberExpression(member) => {
                member.expression.without_parentheses().span() == node.span()
            }
            AstKind::ImportSpecifier(_)
            | AstKind::ImportDefaultSpecifier(_)
            | AstKind::ImportNamespaceSpecifier(_)
            | AstKind::ImportExpression(_)
            | AstKind::ImportAttribute(_) => true,
            _ => false,
        };
        if is_skipped {
            return;
        }
        let is_tag = matches!(
            parent.kind(),
            AstKind::JSXOpeningElement(_)
                | AstKind::JSXClosingElement(_)
                | AstKind::JSXMemberExpression(_)
        );
        if is_tag {
            if self.is_import_x()
                && !is_in_closing_tag(node.id(), ctx)
                && !(is_opening_tag(node.id(), ctx)
                    && name.starts_with(|it: char| it.is_ascii_lowercase()))
                && declared_scope_of_tag(ctx, name, node.id()) == Some(ScopeKind::Module)
            {
                self.report(description, node.span());
            }
            return;
        }
        if !self.is_import(name, node.id(), node.id()) {
            return;
        }
        for _ in 0..self.count_in_estree(node, parent) {
            self.report(description, node.span());
        }
    }

    /// Number of times that ESLint visits a name. `{ a }` and `export { a }` hold it twice.
    ///
    /// `eslint-plugin-import-x` only counts a node that is a reference. That is one of the two, but
    /// ESLint's own parser puts one and the same node into both places of `export { a }`.
    fn count_in_estree(&self, node: &AstNode<'a>, parent: &AstNode<'a>) -> usize {
        let is_twice = match parent.kind() {
            AstKind::ObjectProperty(property) => {
                !self.is_import_x()
                    && property.shorthand
                    && !matches!(property.key, PropertyKey::StringLiteral(_))
            }
            AstKind::BindingProperty(property) => !self.is_import_x() && property.shorthand,
            AstKind::ExportSpecifier(specifier) => {
                specifier.local.span() == specifier.exported.span()
                    && !(self.is_import_x() && self.imports.ctx.source_type().is_typescript())
            }
            _ => false,
        };
        // Oxc holds one node for the key and one for the value of some of these
        let is_key = matches!(node.kind(), AstKind::IdentifierName(_));
        match (is_twice, is_key) {
            (false, _) => 1,
            (true, true) => 0,
            (true, false) => 2,
        }
    }

    fn check_member(&self, module: &Module, name: &str, span: Span) -> Option<Module> {
        let exported: Exported = module.get(name, &self.imports);
        if let Some(description) = exported.deprecation() {
            self.report(description, span);
        }
        exported.namespace(&self.imports)
    }

    fn visit_member(&self, first: Member<'a>) {
        let Some((object, identifier)) = first.object else { return };
        let namespace = self.namespaces.iter().rfind(|(known, _)| *known == object);
        let Some((_, module)) = namespace else { return };
        if !self.is_import(object, first.node, identifier) {
            return;
        }
        let mut module = module.clone();
        let mut current = Some(first);
        while let Some(member) = current.filter(|member| !member.is_computed) {
            let Some(name) = member.property else { return };
            let Some(next) = self.check_member(&module, name, member.property_span) else { return };
            module = next;
            current = member.parent(self.imports.ctx);
        }
    }

    fn visit_tag(&self, first: TagMember<'a>) {
        let ctx = self.imports.ctx;
        let Some((object, identifier)) = first.object.filter(|_| self.is_import_x()) else {
            return;
        };
        let namespace = self.namespaces.iter().rfind(|(known, _)| *known == object);
        let Some((_, module)) = namespace else { return };
        if is_in_closing_tag(first.node, ctx)
            || declared_scope_of_tag(ctx, object, identifier) != Some(ScopeKind::Module)
        {
            return;
        }
        let mut module = module.clone();
        let mut current = Some(first);
        while let Some(member) = current {
            let next = self.check_member(&module, member.property, member.property_span);
            let Some(next) = next else { return };
            module = next;
            current = member.parent(ctx);
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoDeprecated>();
}
