use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        BindingPattern, Expression, FormalParameters, MethodDefinitionType, ObjectMethodKind,
        PropertyDefinitionType, PropertyKey, VariableDeclarator,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        eslint_blocks::member_expression,
        estree_nodes::{identifier_name, is_function, property_name},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoUnderscoreDangle(Box<Config>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
#[expect(clippy::struct_excessive_bools, reason = "these are the options of the original")]
struct Config {
    /// Names that may have the underscore.
    allow: Vec<String>,
    /// Whether to allow it in members of `super`.
    allow_after_super: bool,
    /// Whether to allow it in members of `this`.
    allow_after_this: bool,
    /// Whether to allow it in members of `this.constructor`.
    allow_after_this_constructor: bool,
    /// Whether to allow it in names of parameters.
    allow_function_params: bool,
    /// Whether to allow it in names from an array pattern.
    allow_in_array_destructuring: bool,
    /// Whether to allow it in names from an object pattern.
    allow_in_object_destructuring: bool,
    /// Whether to check names of class fields.
    enforce_in_class_fields: bool,
    /// Whether to check names of methods.
    enforce_in_method_names: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            allow: vec![],
            allow_after_super: false,
            allow_after_this: false,
            allow_after_this_constructor: false,
            allow_function_params: true,
            allow_in_array_destructuring: true,
            allow_in_object_destructuring: true,
            enforce_in_class_fields: false,
            enforce_in_method_names: false,
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows names that start or end with an underscore.
    ///
    /// ### Why is this bad?
    ///
    /// Such an underscore often marks something as private, but nothing enforces it. A `#private`
    /// name does.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const items_ = [];
    /// store._reset();
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const items = [];
    /// store.reset();
    /// ```
    NoUnderscoreDangle,
    eslint,
    suspicious,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow dangling underscores in identifiers.",
);

/// Name of a key, which the original reads as `node.key.name`. `[name]` has one too.
fn key_name<'a>(key: &PropertyKey<'a>) -> Option<&'a str> {
    match key {
        PropertyKey::StaticIdentifier(id) => Some(id.name.as_str()),
        PropertyKey::PrivateIdentifier(id) => Some(id.name.as_str()),
        key => key.as_expression().and_then(identifier_name),
    }
}

impl NoUnderscoreDangle {
    /// Whether the name has the underscore and no option allows it.
    fn is_reported(&self, name: &str) -> bool {
        name != "_"
            && (name.starts_with('_') || name.ends_with('_'))
            && !self.0.allow.iter().any(|allowed| allowed == name)
    }

    fn check_key(&self, key: &PropertyKey, span: Span, ctx: &LintContext) {
        if let Some(name) = key_name(key).filter(|name| self.is_reported(name)) {
            let hash = if key.is_private_identifier() { "#" } else { "" };
            report(&format!("{hash}{name}"), span, ctx);
        }
    }

    fn check_parameters(&self, parameters: &FormalParameters, ctx: &LintContext) {
        for parameter in &parameters.items {
            // A parameter property is another kind of node in ESTree
            if parameter.accessibility.is_some() || parameter.readonly || parameter.r#override {
                continue;
            }
            if let BindingPattern::BindingIdentifier(id) = &parameter.pattern
                && self.is_reported(&id.name)
            {
                // Without the decorators
                report(&id.name, Span::new(id.span.start, parameter.span.end), ctx);
            }
        }
        if let Some(rest) = &parameters.rest
            && let BindingPattern::BindingIdentifier(id) = &rest.rest.argument
            && self.is_reported(&id.name)
        {
            report(&id.name, rest.span, ctx);
        }
    }

    fn check_declarator(&self, node: NodeId, declarator: &VariableDeclarator, ctx: &LintContext) {
        // Leaves most declarations before anything needs the scopes
        if !declarator.id.any_binding_identifiers(&mut |id| self.is_reported(&id.name)) {
            return;
        }
        let scopes = ctx.scope_manager();
        for variable in scopes.declared_variables(node) {
            let variable = &scopes.variables[*variable];
            let Some(at) = variable.defs.iter().position(|definition| definition.node == node)
            else {
                continue;
            };
            let around = ctx.nodes().ancestor_kinds(variable.identifiers[at].node).find(|kind| {
                matches!(
                    kind,
                    AstKind::VariableDeclarator(_)
                        | AstKind::ArrayPattern(_)
                        | AstKind::ObjectPattern(_)
                )
            });
            let is_allowed = match around {
                Some(AstKind::ArrayPattern(_)) => self.0.allow_in_array_destructuring,
                Some(AstKind::ObjectPattern(_)) => self.0.allow_in_object_destructuring,
                _ => false,
            };
            if !is_allowed && self.is_reported(variable.name) {
                report(variable.name, declarator.span, ctx);
            }
        }
    }

    /// Whether an option allows any name after this object.
    fn allows_object(&self, object: &Expression) -> bool {
        match object {
            Expression::ThisExpression(_) => self.0.allow_after_this,
            Expression::Super(_) => self.0.allow_after_super,
            object => {
                self.0.allow_after_this_constructor
                    && object.as_member_expression().is_some_and(|member| {
                        property_name(member) == Some("constructor")
                            && matches!(
                                member.object().without_parentheses(),
                                Expression::ThisExpression(_)
                            )
                    })
            }
        }
    }
}

fn report(name: &str, span: Span, ctx: &LintContext) {
    ctx.diagnostic(
        OxcDiagnostic::warn(format!("Unexpected dangling '_' in '{name}'.")).with_label(span),
    );
}

impl Rule for NoUnderscoreDangle {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::Function(function) if is_function(node.kind()) => {
                if function.is_declaration()
                    && let Some(id) = &function.id
                    && self.is_reported(&id.name)
                {
                    report(&id.name, function.span, ctx);
                }
                if !self.0.allow_function_params {
                    self.check_parameters(&function.params, ctx);
                }
            }
            AstKind::ArrowFunctionExpression(arrow) if !self.0.allow_function_params => {
                self.check_parameters(&arrow.params, ctx);
            }
            AstKind::VariableDeclarator(declarator) => {
                self.check_declarator(node.id(), declarator, ctx);
            }
            AstKind::StaticMemberExpression(_)
            | AstKind::ComputedMemberExpression(_)
            | AstKind::PrivateFieldExpression(_)
            | AstKind::TSQualifiedName(_) => {
                let name = match node.kind() {
                    AstKind::StaticMemberExpression(member) => Some(member.property.name.as_str()),
                    AstKind::PrivateFieldExpression(member) => Some(member.field.name.as_str()),
                    AstKind::TSQualifiedName(name) => Some(name.right.name.as_str()),
                    // `a[_b]` counts as well
                    AstKind::ComputedMemberExpression(member) => {
                        identifier_name(&member.expression)
                    }
                    _ => None,
                };
                let is_reported = |name: &&str| *name != "__proto__" && self.is_reported(name);
                if let Some(name) = name.filter(is_reported)
                    && let Some(member) = member_expression(node, ctx)
                    && !member.object_expression.is_some_and(|object| self.allows_object(object))
                {
                    report(name, member.span, ctx);
                }
            }
            AstKind::MethodDefinition(method)
                if self.0.enforce_in_method_names
                    && method.r#type == MethodDefinitionType::MethodDefinition =>
            {
                self.check_key(&method.key, method.span, ctx);
            }
            AstKind::ObjectMethodProperty(method)
                if self.0.enforce_in_method_names && method.kind == ObjectMethodKind::Method =>
            {
                self.check_key(&method.key, method.span, ctx);
            }
            AstKind::PropertyDefinition(property)
                if self.0.enforce_in_class_fields
                    && property.r#type == PropertyDefinitionType::PropertyDefinition =>
            {
                self.check_key(&property.key, property.span(), ctx);
            }
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnderscoreDangle>();
}
