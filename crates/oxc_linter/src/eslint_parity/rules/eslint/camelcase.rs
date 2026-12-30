use cow_utils::CowUtils;
use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        MethodDefinitionType, ModuleExportName, PropertyDefinitionType, PropertyKey,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes::{default_value, is_assigned_member, is_expression, is_function, parent},
        ecma_regex::EcmaRegex,
        scope_manager::{Identifier, ScopeManager},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct Camelcase(Box<Options>);

#[derive(Debug, Default, Clone)]
struct Options {
    config: CamelcaseConfig,
    allowed_patterns: Vec<EcmaRegex>,
}

#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct CamelcaseConfig {
    /// Skip names that a destructuring pattern takes over from a property.
    ignore_destructuring: bool,
    /// Skip names that an import takes over from a module.
    ignore_imports: bool,
    /// Skip names of globals.
    ignore_globals: bool,
    /// Whether to check property names.
    properties: Properties,
    /// Names, or regular expressions for names, that are fine.
    allow: Vec<String>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Properties {
    #[default]
    Always,
    Never,
}

fn is_underscored(name: &str) -> bool {
    let body = name.trim_matches('_');
    // `A_CONSTANT` is fine
    body.contains('_') && body != body.cow_to_uppercase()
}

struct Checker<'c, 'a> {
    options: &'c Options,
    ctx: &'c LintContext<'a>,
    scopes: ScopeManager<'a>,
    /// Start of each reported name. A shorthand property is two nodes at one place.
    reported: FxHashSet<u32>,
}

impl<'a> Checker<'_, 'a> {
    fn is_good_name(&self, name: &str) -> bool {
        !is_underscored(name)
            || self.options.config.allow.iter().any(|allowed| allowed == name)
            || self.options.allowed_patterns.iter().any(|pattern| pattern.is_match(name))
    }

    fn report(&mut self, name: &str, span: Span) {
        if self.reported.insert(span.start) {
            self.ctx.diagnostic(
                OxcDiagnostic::warn(format!("Identifier '{name}' is not in camel case."))
                    .with_label(span),
            );
        }
    }

    fn check(&mut self, name: &str, span: Span) {
        if !self.is_good_name(name) {
            self.report(name, span);
        }
    }

    /// Whether a variable has the name of the property or export that it comes from.
    fn equals_to_original_name(&self, id: Identifier<'a>) -> bool {
        let mut around = parent(id.node, self.ctx);
        // A default value can sit in between, as in `{ a = 1 }`
        if matches!(
            around.kind(),
            AstKind::AssignmentPattern(_) | AstKind::AssignmentTargetWithDefault(_)
        ) {
            around = parent(around.id(), self.ctx);
        }
        let key = match around.kind() {
            AstKind::BindingProperty(property) => &property.key,
            AstKind::ObjectProperty(property) => &property.key,
            AstKind::AssignmentTargetPropertyProperty(property) => &property.name,
            AstKind::AssignmentTargetPropertyIdentifier(property) => {
                return property.binding.name == id.name;
            }
            AstKind::ImportSpecifier(specifier) => return specifier.imported.name() == id.name,
            _ => return false,
        };
        matches!(key, PropertyKey::StaticIdentifier(key) if key.name == id.name)
    }

    fn report_reference(&mut self, id: Identifier<'a>) {
        let around = parent(id.node, self.ctx).kind();
        // The original skips calls and default values, and does not know why
        if matches!(around, AstKind::CallExpression(_) | AstKind::NewExpression(_))
            || default_value(around).is_some_and(|value| is_expression(value, id.node))
            || (self.options.config.ignore_destructuring && self.equals_to_original_name(id))
            || self.is_import_attribute_key(id.node)
        {
            return;
        }
        self.report(id.name, id.span);
    }

    /// Reports every variable that a node declares, with the places that use it.
    fn check_declared_variables(&mut self, node: NodeId, is_import: bool) {
        let ignores_original_name = if is_import {
            self.options.config.ignore_imports
        } else {
            self.options.config.ignore_destructuring
        };
        for variable in self.scopes.declared_variables(node).to_vec() {
            let variable = &self.scopes.variables[variable];
            let (name, references) = (variable.name, variable.references.clone());
            let Some(id) = variable.identifiers.first().copied() else { continue };
            if self.is_good_name(name) {
                continue;
            }
            if !(ignores_original_name && self.equals_to_original_name(id)) {
                self.report(id.name, id.span);
            }
            for reference in references {
                let reference = &self.scopes.references[reference];
                // The original skips the first value of a variable, but forgets that for an import
                // that TypeScript code declares again
                if is_import || !reference.is_init {
                    self.report_reference(reference.identifier);
                }
            }
        }
    }

    /// Reports globals, declared by the config or not at all.
    fn check_globals(&mut self) {
        let global = self.scopes.global_scope();
        let mut references = global.through.clone();
        if !self.options.config.ignore_globals {
            references.extend(
                global
                    .variables
                    .iter()
                    .map(|variable| &self.scopes.variables[*variable])
                    .filter(|variable| variable.identifiers.is_empty())
                    .flat_map(|variable| &variable.references),
            );
        }
        for reference in references {
            let id = self.scopes.references[reference].identifier;
            if !self.is_good_name(id.name) {
                self.report_reference(id);
            }
        }
    }

    fn check_key(&mut self, key: &PropertyKey<'a>) {
        if self.options.config.properties == Properties::Never {
            return;
        }
        match key {
            PropertyKey::StaticIdentifier(id) if !self.is_import_attribute_key(id.node_id()) => {
                self.check(&id.name, id.span);
            }
            PropertyKey::PrivateIdentifier(id) if !self.is_good_name(&id.name) => {
                if self.reported.insert(id.span.start) {
                    self.ctx.diagnostic(
                        OxcDiagnostic::warn(format!("#{} is not in camel case.", id.name))
                            .with_label(id.span),
                    );
                }
            }
            _ => {}
        }
    }

    /// Matches `type` in `import("a", { with: { type: "json" } })`. The host picks these names.
    fn is_import_attribute_key(&self, node: NodeId) -> bool {
        let mut property = parent(node, self.ctx);
        loop {
            let AstKind::ObjectProperty(inner) = property.kind() else { return false };
            let is_key = inner.key.node_id() == node || inner.shorthand;
            if property.id() == parent(node, self.ctx).id() && !is_key {
                return false;
            }
            if inner.key.is_expression() {
                return false;
            }
            let object = parent(property.id(), self.ctx);
            let around = parent(object.id(), self.ctx);
            match around.kind() {
                AstKind::ImportExpression(import) => {
                    return import
                        .options
                        .as_ref()
                        .is_some_and(|options| is_expression(options, object.id()));
                }
                AstKind::ObjectProperty(outer) if is_expression(&outer.value, object.id()) => {
                    property = around;
                }
                _ => return false,
            }
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires names in camel case.
    ///
    /// ### Why is this bad?
    ///
    /// One naming style makes code easier to read. This rule reports a name with an underscore in
    /// the middle, unless the whole name is upper case like `MAX_SIZE`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import { no_camelcased } from "external-module";
    ///
    /// var my_favorite_color = "#112C85";
    /// obj.do_something = function () {};
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import { no_camelcased as camelCased } from "external-module";
    ///
    /// var myFavoriteColor = "#112C85";
    /// var MY_FAVORITE_COLOR = "#112C85";
    /// obj.do_something();
    /// ```
    Camelcase,
    eslint,
    style,
    config = CamelcaseConfig,
    version = "1.100.0",
    short_description = "Enforce camelcase naming convention.",
);

impl Rule for Camelcase {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let config =
            serde_json::from_value::<DefaultRuleConfig<CamelcaseConfig>>(value)?.into_inner();
        let allowed_patterns = config
            .allow
            .iter()
            .map(|pattern| EcmaRegex::new(pattern, "u").map_err(serde::de::Error::custom))
            .collect::<Result<_, _>>()?;
        Ok(Self(Box::new(Options { config, allowed_patterns })))
    }

    fn run_once(&self, ctx: &LintContext) {
        // An escape can hide an underscore
        if !ctx.source_text().contains(['_', '\\']) {
            return;
        }
        let mut checker = Checker {
            options: &self.0,
            ctx,
            scopes: ScopeManager::new(ctx),
            reported: FxHashSet::default(),
        };
        checker.check_globals();
        for node in ctx.nodes() {
            match node.kind() {
                kind @ (AstKind::VariableDeclaration(_)
                | AstKind::Function(_)
                | AstKind::ArrowFunctionExpression(_)
                | AstKind::Class(_)
                | AstKind::CatchClause(_)) => {
                    if !matches!(kind, AstKind::Function(_)) || is_function(kind) {
                        checker.check_declared_variables(node.id(), false);
                    }
                }
                AstKind::ImportDeclaration(_) => checker.check_declared_variables(node.id(), true),
                AstKind::ObjectProperty(property) => checker.check_key(&property.key),
                AstKind::ObjectMethodProperty(method) => checker.check_key(&method.key),
                AstKind::MethodDefinition(method)
                    if method.r#type == MethodDefinitionType::MethodDefinition =>
                {
                    checker.check_key(&method.key);
                }
                AstKind::PropertyDefinition(property)
                    if property.r#type == PropertyDefinitionType::PropertyDefinition =>
                {
                    checker.check_key(&property.key);
                }
                // Reading a property is fine, because the object can come from elsewhere
                AstKind::StaticMemberExpression(member)
                    if self.0.config.properties == Properties::Always
                        && is_assigned_member(node.id(), ctx) =>
                {
                    checker.check(&member.property.name, member.property.span);
                }
                AstKind::ExportAllDeclaration(export) => {
                    if let Some(ModuleExportName::IdentifierName(id)) = &export.exported {
                        checker.check(&id.name, id.span);
                    }
                }
                AstKind::ExportSpecifier(specifier) => match &specifier.exported {
                    ModuleExportName::IdentifierName(id) => checker.check(&id.name, id.span),
                    ModuleExportName::IdentifierReference(id) => checker.check(&id.name, id.span),
                    ModuleExportName::StringLiteral(_) => {}
                },
                AstKind::LabelIdentifier(label) => checker.check(&label.name, label.span),
                _ => {}
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<Camelcase>();
}
