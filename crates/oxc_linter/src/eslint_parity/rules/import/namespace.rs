use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        BindingPattern, Expression, ImportDeclaration, ImportDeclarationSpecifier, ObjectPattern,
        VariableDeclarator,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        import::{
            Original, declared_scope, declared_scope_of_tag, declared_variable, key_identifier,
        },
        import_exported::Module,
        import_file::ImportContext,
        import_member::{Member, TagMember, is_in_closing_tag, parent_of},
        import_module::name_of,
        js_text::js_text,
        scope_manager::ScopeKind,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct Namespace(NamespaceRule);

/// The body of the rule. `rules/import_x/namespace.rs` runs it too.
#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct NamespaceRule {
    /// Allow `namespace[name]`, which this rule cannot check.
    allow_computed: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports `a.name` if `a` stands for a whole module that has no export of that name.
    ///
    /// ### Why is this bad?
    ///
    /// The value is `undefined`, which often shows up much later as another error.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// // a.js: export const value = 1;
    /// import * as a from "./a";
    /// a.valeu;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// // a.js: export const value = 1;
    /// import * as a from "./a";
    /// a.value;
    /// ```
    Namespace,
    import,
    correctness,
    config = NamespaceRule,
    version = "1.100.0",
    short_description = "Require that every used member of an imported module exists.",
);

impl Rule for Namespace {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        NamespaceRule::new(value).map(Self)
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::Import);
    }
}

impl NamespaceRule {
    /// # Errors
    /// Returns an error for options of the wrong type.
    pub fn new(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    pub fn run(&self, ctx: &LintContext, original: Original) {
        let imports = ImportContext::new(ctx, original);
        let mut visit = Visit { rule: self, imports, namespaces: vec![] };
        for node in ctx.nodes().iter() {
            if let AstKind::ImportDeclaration(import) = node.kind()
                && matches!(ctx.nodes().parent_kind(node.id()), AstKind::Program(_))
            {
                visit.visit_import(import);
            }
        }
        if visit.namespaces.is_empty() {
            return;
        }
        for node in ctx.nodes().iter() {
            if let Some(member) = Member::new(node, ctx) {
                visit.visit_member(member);
            } else if let Some(member) = TagMember::new(node) {
                visit.visit_tag(member);
            } else if let AstKind::VariableDeclarator(declarator) = node.kind() {
                visit.visit_declarator(declarator);
            }
        }
    }
}

struct Visit<'c, 'a> {
    rule: &'c NamespaceRule,
    imports: ImportContext<'c, 'a>,
    /// Names in the file that stand for a module.
    namespaces: Vec<(&'a str, Module)>,
}

impl<'a> Visit<'_, 'a> {
    fn report(&self, message: String, span: Span) {
        self.imports.ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
    }

    fn is_import_x(&self) -> bool {
        self.imports.original == Original::ImportX
    }

    fn namespace(&self, name: &str) -> Option<Module> {
        self.namespaces.iter().rfind(|(known, _)| *known == name).map(|(_, module)| module.clone())
    }

    fn visit_import(&mut self, import: &'a ImportDeclaration<'a>) {
        let specifiers = import.specifiers.as_ref().map_or(&[][..], |it| it.as_slice());
        if specifiers.is_empty() {
            return;
        }
        let Some(module) = self.imports.module_without_error(&import.source) else { return };
        for specifier in specifiers {
            let name = match specifier {
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(specifier) => {
                    if !module.has_exports(&self.imports) {
                        let source = js_text(import.source.value);
                        let message = format!("No exported names found in module '{source}'.");
                        self.report(message, specifier.span);
                    }
                    self.namespaces.push((specifier.local.name.as_str(), module.clone()));
                    continue;
                }
                ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => "default".to_string(),
                ImportDeclarationSpecifier::ImportSpecifier(specifier) => {
                    name_of(&specifier.imported)
                }
            };
            let exported = module.get(&name, &self.imports);
            if let Some(namespace) = exported.namespace(&self.imports) {
                self.namespaces.push((specifier.local().name.as_str(), namespace));
            }
        }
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

    /// Whether the module exports something under the name that the place can use.
    fn has(&self, module: &Module, name: &str, is_type: bool) -> bool {
        if !module.has(name, &self.imports) {
            // JavaScript files declare types in comments
            return matches!(module, Module::ImportX(info)
                if is_type && !is_typescript_file(&info.path) && info.may_have_jsdoc_type(name));
        }
        match module {
            Module::ImportX(info) if !is_type => info.may_be_value(name, &self.imports),
            _ => true,
        }
    }

    fn report_missing(&self, name: &str, path: &[&str], span: Span) {
        let depth = if path.len() > 1 { "deeply " } else { "" };
        let path = path.join(".");
        self.report(format!("'{name}' not found in {depth}imported namespace '{path}'."), span);
    }

    fn report_computed(&self, path: &str, span: Span) {
        self.report(
            format!("Unable to validate computed reference to imported namespace '{path}'."),
            span,
        );
    }

    fn visit_member(&self, first: Member<'a>) {
        let ctx = self.imports.ctx;
        let Some((object, identifier)) = first.object else { return };
        let Some(mut module) = self.namespace(object) else { return };
        if !self.is_import(object, first.node, identifier) {
            return;
        }
        let parent = parent_of(first.node, ctx);
        if let AstKind::AssignmentExpression(assignment) = parent.kind()
            && assignment.left.span() == first.span
        {
            self.report(format!("Assignment to member of namespace '{object}'."), parent.span());
        }
        let mut path = vec![object];
        let mut current = Some(first);
        while let Some(member) = current {
            if member.is_computed {
                if !self.rule.allow_computed {
                    let own_object = member.object.map_or("undefined", |(name, _)| name);
                    let path =
                        if self.is_import_x() { path.join(".") } else { own_object.to_string() };
                    self.report_computed(&path, member.property_span);
                }
                return;
            }
            let Some(name) = member.property else { return };
            if !self.has(&module, name, first.is_type) {
                self.report_missing(name, &path, member.property_span);
                return;
            }
            path.push(name);
            let Some(next) = module.get(name, &self.imports).namespace(&self.imports) else {
                return;
            };
            module = next;
            current = member.parent(ctx);
        }
    }

    fn visit_tag(&self, first: TagMember<'a>) {
        let ctx = self.imports.ctx;
        let Some((object, identifier)) = first.object else { return };
        let Some(mut module) = self.namespace(object) else { return };
        if !self.is_import_x() {
            if !module.has(first.property, &self.imports) {
                self.report_missing(first.property, &[object], first.property_span);
            }
            return;
        }
        if is_in_closing_tag(first.node, ctx)
            || declared_scope_of_tag(ctx, object, identifier) != Some(ScopeKind::Module)
        {
            return;
        }
        let mut path = vec![object];
        let mut current = Some(first);
        while let Some(member) = current {
            let name = member.property;
            if !self.has(&module, name, false) {
                self.report_missing(name, &path, member.property_span);
                return;
            }
            path.push(name);
            let Some(next) = module.get(name, &self.imports).namespace(&self.imports) else {
                return;
            };
            module = next;
            current = member.parent(ctx);
        }
    }

    fn visit_declarator(&self, declarator: &VariableDeclarator<'a>) {
        let init = declarator.init.as_ref().map(Expression::without_parentheses);
        let Some(Expression::Identifier(name)) = init else { return };
        let Some(module) = self.namespace(&name.name) else { return };
        if let BindingPattern::ObjectPattern(pattern) = &declarator.id
            && self.is_import(&name.name, name.node_id(), name.node_id())
        {
            self.check_pattern(pattern, &module, &mut vec![name.name.as_str()]);
        }
    }

    fn check_pattern<'p>(
        &self,
        pattern: &'p ObjectPattern<'a>,
        module: &Module,
        path: &mut Vec<&'p str>,
    ) {
        for property in &pattern.properties {
            let is_computed = property.key.is_expression();
            if is_computed && self.is_import_x() {
                if !self.rule.allow_computed {
                    let key = property.key.as_expression().map(Expression::without_parentheses);
                    let span = key.map_or_else(|| property.key.span(), GetSpan::span);
                    self.report_computed(&path.join("."), span);
                }
                continue;
            }
            let Some((name, _)) = key_identifier(&property.key) else {
                self.report("Only destructure top-level names.".to_string(), property.span);
                continue;
            };
            if !self.has(module, name, false) {
                self.report_missing(name, path, property.span);
                continue;
            }
            let value = match &property.value {
                BindingPattern::AssignmentPattern(assignment) if self.is_import_x() => {
                    &assignment.left
                }
                value => value,
            };
            if let BindingPattern::ObjectPattern(inner) = value
                && let Some(next) = module.get(name, &self.imports).namespace(&self.imports)
            {
                path.push(name);
                self.check_pattern(inner, &next, path);
                path.pop();
            }
        }
    }
}

fn is_typescript_file(path: &str) -> bool {
    [".ts", ".tsx", ".cts", ".mts", ".ctsx", ".mtsx"].iter().any(|end| path.ends_with(end))
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<Namespace>();
}
