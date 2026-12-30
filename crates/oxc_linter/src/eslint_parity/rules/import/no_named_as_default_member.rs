use oxc_ast::{
    AstKind,
    ast::{BindingPattern, Expression, ImportDeclarationSpecifier},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        import::{Original, declared_scope_of_tag, declared_variable, key_identifier},
        import_exported::Module,
        import_file::ImportContext,
        import_member::{Member, TagMember, is_in_closing_tag},
        import_module_info::{Kind, KindOf},
        scope_manager::ScopeKind,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoNamedAsDefaultMember;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports `a.value` if `a` is a default import and the module also exports `value` by name.
    ///
    /// ### Why is this bad?
    ///
    /// The default export and the module are two different things. Such code often means the named
    /// export, and only works while a build tool mixes the two.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// // a.js: export default {}; export const value = 2;
    /// import a from "./a";
    /// a.value;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// // a.js: export default {}; export const value = 2;
    /// import { value } from "./a";
    /// value;
    /// ```
    NoNamedAsDefaultMember,
    import,
    suspicious,
    version = "1.100.0",
    short_description = "Disallow access to a named export through the default import.",
);

impl Rule for NoNamedAsDefaultMember {
    fn run_once(&self, ctx: &LintContext) {
        check(ctx, Original::Import);
    }
}

/// `a.name`, `const { name } = a` or `<a.name />`.
struct Lookup<'a> {
    object: &'a str,
    object_node: NodeId,
    name: &'a str,
    span: Span,
    is_tag: bool,
}

/// The body of the rule. `rules/import_x/no_named_as_default_member.rs` runs it too.
pub fn check(ctx: &LintContext, original: Original) {
    let imports = ImportContext::new(ctx, original);
    let mut modules: Vec<(&str, Module, &str)> = vec![];
    for node in ctx.nodes().iter() {
        let AstKind::ImportDeclaration(import) = node.kind() else { continue };
        for specifier in import.specifiers.iter().flatten() {
            if let ImportDeclarationSpecifier::ImportDefaultSpecifier(specifier) = specifier
                && let Some(module) = imports.module_without_error(&import.source)
            {
                let source = import.source.value.as_str().unwrap_or_default();
                modules.push((specifier.local.name.as_str(), module, source));
            }
        }
    }
    if modules.is_empty() {
        return;
    }
    for lookup in find_lookups(ctx, original) {
        let module = modules.iter().rfind(|(name, ..)| *name == lookup.object);
        let Some((_, module, source)) = module else { continue };
        let name = lookup.name;
        if name == "default" || !is_other_export(module, &lookup, &imports) {
            continue;
        }
        let object = lookup.object;
        ctx.diagnostic(
            OxcDiagnostic::warn(format!(
                "Caution: `{object}` also has a named export `{name}`. Check if you meant to write `import {{{name}}} from '{source}'` instead."
            ))
            .with_label(lookup.span),
        );
    }
}

fn find_lookups<'a>(ctx: &LintContext<'a>, original: Original) -> Vec<Lookup<'a>> {
    let is_import_x = original == Original::ImportX;
    let mut lookups = vec![];
    for node in ctx.nodes().iter() {
        if let Some(member) = Member::new(node, ctx) {
            let is_plain =
                !member.is_computed && !matches!(node.kind(), AstKind::PrivateFieldExpression(_));
            if let (Some((object, object_node)), Some(name)) = (member.object, member.property)
                // The other original also takes `a[name]`
                && (is_plain || !is_import_x)
            {
                let span = member.span;
                lookups.push(Lookup { object, object_node, name, span, is_tag: false });
            }
        } else if let Some(member) = TagMember::new(node)
            && is_import_x
            && !is_in_closing_tag(node.id(), ctx)
            && let Some((object, object_node)) = member.object
        {
            let (name, span) = (member.property, oxc_span::GetSpan::span(node));
            lookups.push(Lookup { object, object_node, name, span, is_tag: true });
        } else if let AstKind::VariableDeclarator(declarator) = node.kind()
            && let BindingPattern::ObjectPattern(pattern) = &declarator.id
            && let Some(Expression::Identifier(object)) =
                declarator.init.as_ref().map(Expression::without_parentheses)
        {
            for property in &pattern.properties {
                let is_computed = property.key.is_expression();
                if let Some((name, span)) = key_identifier(&property.key)
                    && (!is_computed || !is_import_x)
                {
                    lookups.push(Lookup {
                        object: object.name.as_str(),
                        object_node: object.node_id(),
                        name,
                        span,
                        is_tag: false,
                    });
                }
            }
        }
    }
    lookups
}

/// Whether the module exports the name next to its default export.
fn is_other_export(module: &Module, lookup: &Lookup, imports: &ImportContext) -> bool {
    match module {
        Module::Import(map) => map.own.contains_key(lookup.name),
        Module::ImportX(info) => {
            let scope = || {
                if lookup.is_tag {
                    return declared_scope_of_tag(imports.ctx, lookup.object, lookup.object_node);
                }
                let variable = declared_variable(imports.ctx, lookup.object_node)?;
                let manager = imports.ctx.scope_manager();
                Some(manager.scopes[manager.variables[variable].scope].kind)
            };
            info.has_explicit(lookup.name)
                && info.kind(lookup.name, false, imports) != KindOf::Known(Kind::Type)
                && scope() == Some(ScopeKind::Module)
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoNamedAsDefaultMember>();
}
