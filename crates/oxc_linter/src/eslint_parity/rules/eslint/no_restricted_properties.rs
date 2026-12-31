use rustc_hash::FxHashMap;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{AssignmentTargetProperty, Expression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::AstNode;
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        ast_utils::{get_static_property_name, member_node_name},
        estree_nodes::{default_value, estree_span, identifier_name, member_expression, parent},
    },
    rule::Rule,
};

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Restriction {
    object: Option<String>,
    property: Option<String>,
    /// Objects on which a restricted property may be used.
    allow_objects: Option<Vec<String>>,
    /// Properties that a restricted object may be used with.
    allow_properties: Option<Vec<String>>,
    message: Option<String>,
}

/// What the options say about one name.
#[derive(Debug, Clone)]
struct Limit {
    allowed: Option<Vec<String>>,
    message: Option<String>,
}

#[derive(Debug, Default, Clone)]
pub struct Config {
    /// `object.property`, by object and then property.
    pairs: FxHashMap<String, FxHashMap<String, Limit>>,
    objects: FxHashMap<String, Limit>,
    properties: FxHashMap<String, Limit>,
}

#[derive(Debug, Default, Clone)]
pub struct NoRestrictedProperties(Box<Config>);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows the properties and objects that the options list.
    ///
    /// ### Why is this bad?
    ///
    /// A project can keep out methods that it has a better way for.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule with
    /// `[{ "object": "arguments", "property": "callee" }]`:
    /// ```js
    /// arguments.callee;
    /// ```
    ///
    /// Examples of **correct** code for this rule with the same option:
    /// ```js
    /// arguments.length;
    /// ```
    NoRestrictedProperties,
    eslint,
    restriction,
    config = Vec<Restriction>,
    version = "1.100.0",
    short_description = "Disallow certain properties on certain objects.",
);

impl Config {
    fn check(&self, object: Option<&str>, property: &str, span: Span, ctx: &LintContext) {
        let limit = object.and_then(|object| match self.pairs.get(object) {
            // With pairs for this object, a limit on the whole object does not count
            Some(properties) => properties.get(property),
            None => self.objects.get(object),
        });
        let is_allowed = |allowed: &Option<Vec<String>>, name: Option<&str>| {
            name.is_some_and(|name| {
                allowed.as_ref().is_some_and(|allowed| allowed.iter().any(|it| it == name))
            })
        };
        let suffix = |limit: &Limit| {
            limit
                .message
                .as_ref()
                .filter(|message| !message.is_empty())
                .map_or_else(String::new, |message| format!(" {message}"))
        };
        let message = if let Some(limit) = limit
            && !is_allowed(&limit.allowed, Some(property))
        {
            let object = object.unwrap_or_default();
            let allowed = limit.allowed.as_ref().map_or_else(String::new, |allowed| {
                format!(" Only these properties are allowed: {}.", allowed.join(", "))
            });
            format!(
                "'{object}.{property}' is restricted from being used.{allowed}{}",
                suffix(limit)
            )
        } else if let Some(limit) = self.properties.get(property)
            && !is_allowed(&limit.allowed, object)
        {
            let allowed = limit.allowed.as_ref().map_or_else(String::new, |allowed| {
                format!(
                    " Property '{property}' is only allowed on these objects: {}.",
                    allowed.join(", ")
                )
            });
            format!("'{property}' is restricted from being used.{allowed}{}", suffix(limit))
        } else {
            return;
        };
        ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
    }

    /// Checks the names that an object pattern takes out of a value.
    fn check_pattern<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let names: Vec<Option<String>> = match node.kind() {
            AstKind::ObjectPattern(pattern) => pattern
                .properties
                .iter()
                .map(|property| get_static_property_name(&property.key))
                .collect(),
            AstKind::ObjectAssignmentTarget(target) => target
                .properties
                .iter()
                .map(|property| match property {
                    AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(property) => {
                        Some(property.binding.name.to_string())
                    }
                    AssignmentTargetProperty::AssignmentTargetPropertyProperty(property) => {
                        get_static_property_name(&property.name)
                    }
                })
                .collect(),
            _ => return,
        };
        // Only a name on the other side of `=` says what the object is
        let around = parent(node.id(), ctx);
        let source: Option<&Expression> = match around.kind() {
            AstKind::VariableDeclarator(declarator) => declarator.init.as_ref(),
            AstKind::AssignmentExpression(assignment) => Some(&assignment.right),
            kind => default_value(kind),
        };
        let object = source.and_then(identifier_name);
        let span = estree_span(ctx, node);
        for name in names.into_iter().flatten() {
            self.check(object, &name, span, ctx);
        }
    }
}

impl Rule for NoRestrictedProperties {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let restrictions: Vec<Restriction> =
            if value.is_null() { Vec::new() } else { serde_json::from_value(value)? };
        let mut config = Config::default();
        for restriction in restrictions {
            let message = restriction.message;
            match (restriction.object, restriction.property) {
                (None, Some(property)) => {
                    let limit = Limit { allowed: restriction.allow_objects, message };
                    config.properties.insert(property, limit);
                }
                (Some(object), None) => {
                    let limit = Limit { allowed: restriction.allow_properties, message };
                    config.objects.insert(object, limit);
                }
                (Some(object), Some(property)) => {
                    let limit = Limit { allowed: None, message };
                    config.pairs.entry(object).or_default().insert(property, limit);
                }
                (None, None) => {}
            }
        }
        Ok(Self(Box::new(config)))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if !matches!(
            node.kind(),
            AstKind::StaticMemberExpression(_)
                | AstKind::ComputedMemberExpression(_)
                | AstKind::PrivateFieldExpression(_)
                | AstKind::TSQualifiedName(_)
                | AstKind::ObjectPattern(_)
                | AstKind::ObjectAssignmentTarget(_)
        ) {
            return;
        }
        let config = &self.0;
        if config.pairs.is_empty() && config.objects.is_empty() && config.properties.is_empty() {
            return;
        }
        if let Some(member) = member_expression(node, ctx) {
            let Some(property) = member_node_name(node) else { return };
            // A qualified name has no expression, but its left side is a name
            let object = member.object_expression.map_or_else(
                || Some(ctx.source_range(member.object)).filter(|text| !text.contains('.')),
                identifier_name,
            );
            config.check(object, &property, member.span, ctx);
        } else {
            config.check_pattern(node, ctx);
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoRestrictedProperties>();
}
