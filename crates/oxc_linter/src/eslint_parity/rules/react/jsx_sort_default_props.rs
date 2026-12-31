use std::borrow::Cow;

use cow_utils::CowUtils;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{Expression, ObjectExpression, ObjectPropertyKind, PropertyDefinitionType, PropertyKey},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes::key_span, react::compare_utf16, react_jsx::variable_in_context,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct JsxSortDefaultProps(Config);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Config {
    /// Compare names without regard to case.
    ignore_case: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires the keys of `defaultProps` to be in alphabetical order.
    ///
    /// ### Why is this bad?
    ///
    /// A sorted list is faster to search.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// Hello.defaultProps = { z: 1, a: 2 };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// Hello.defaultProps = { a: 2, z: 1 };
    /// ```
    JsxSortDefaultProps,
    react,
    style,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce alphabetical order of `defaultProps`.",
);

fn is_default_props(name: &str) -> bool {
    name == "defaultProps" || name == "getDefaultProps"
}

impl JsxSortDefaultProps {
    /// `checkSorted`: reports each key that sorts before the one it is compared with.
    fn check_sorted(&self, object: &ObjectExpression, ctx: &LintContext) {
        let ignore_case = self.0.ignore_case;
        let key = |property: &ObjectPropertyKind| {
            let key = match property {
                ObjectPropertyKind::ObjectProperty(property) => &property.key,
                ObjectPropertyKind::MethodProperty(property) => &property.key,
                ObjectPropertyKind::SpreadProperty(_) => return None,
            };
            let text = ctx.source_range(key_span(key));
            Some(if ignore_case { text.cow_to_lowercase() } else { text.into() })
        };
        let mut previous: Option<Cow<str>> = None;
        for property in &object.properties {
            // A spread starts a new group
            let Some(name) = key(property) else {
                previous = None;
                continue;
            };
            if previous.as_ref().is_some_and(|previous| compare_utf16(previous, &name).is_gt()) {
                ctx.diagnostic(
                    OxcDiagnostic::warn(
                        "Default prop types declarations should be sorted alphabetically",
                    )
                    .with_label(property.span()),
                );
            } else {
                previous = Some(name);
            }
        }
    }

    /// `checkNode`: finds the object in a value, directly or behind a variable.
    fn check_value<'a>(&self, value: &Expression<'a>, ctx: &LintContext<'a>) {
        match value.without_parentheses() {
            Expression::ObjectExpression(object) => self.check_sorted(object, ctx),
            Expression::Identifier(identifier) => {
                let scopes = ctx.scope_manager();
                let Some(variable) =
                    variable_in_context(scopes, identifier.node_id.get(), &identifier.name, ctx)
                else {
                    return;
                };
                let Some(definition) = scopes.variables[variable].defs.first() else { return };
                // Only a declarator has an `init`
                if let AstKind::VariableDeclarator(declarator) = ctx.nodes().kind(definition.node)
                    && let Some(Expression::ObjectExpression(object)) =
                        declarator.init.as_ref().map(Expression::without_parentheses)
                {
                    self.check_sorted(object, ctx);
                }
            }
            _ => {}
        }
    }
}

/// `node.key.name` of a class property. A computed `[defaultProps]` has a name too.
fn key_name<'b>(key: &'b PropertyKey) -> Option<&'b str> {
    match key {
        PropertyKey::StaticIdentifier(identifier) => Some(identifier.name.as_str()),
        PropertyKey::PrivateIdentifier(identifier) => Some(identifier.name.as_str()),
        key => match key.as_expression()?.without_parentheses() {
            Expression::Identifier(identifier) => Some(identifier.name.as_str()),
            _ => None,
        },
    }
}

/// The member that the original looks at, if it is named `defaultProps`.
fn is_default_props_member(kind: AstKind) -> bool {
    match kind {
        AstKind::StaticMemberExpression(member) => is_default_props(&member.property.name),
        AstKind::PrivateFieldExpression(member) => is_default_props(&member.field.name),
        // A computed name counts if it is a variable of that name
        AstKind::ComputedMemberExpression(member) => matches!(
            member.expression.without_parentheses(),
            Expression::Identifier(identifier) if is_default_props(&identifier.name)
        ),
        _ => false,
    }
}

impl Rule for JsxSortDefaultProps {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if !matches!(
            node.kind(),
            AstKind::PropertyDefinition(_)
                | AstKind::StaticMemberExpression(_)
                | AstKind::ComputedMemberExpression(_)
                | AstKind::PrivateFieldExpression(_)
        ) {
            return;
        }
        if let AstKind::PropertyDefinition(property) = node.kind() {
            if property.r#type == PropertyDefinitionType::PropertyDefinition
                && key_name(&property.key).is_some_and(is_default_props)
                && let Some(value) = &property.value
            {
                self.check_value(value, ctx);
            }
            return;
        }
        if !is_default_props_member(node.kind()) {
            return;
        }
        // `node.parent.right`, whatever kind of parent that is
        let mut parent = ctx.nodes().parent_node(node.id());
        while matches!(parent.kind(), AstKind::ParenthesizedExpression(_)) {
            parent = ctx.nodes().parent_node(parent.id());
        }
        let right = match parent.kind() {
            AstKind::AssignmentExpression(assignment) => Some(&assignment.right),
            AstKind::BinaryExpression(binary) => Some(&binary.right),
            AstKind::LogicalExpression(logical) => Some(&logical.right),
            AstKind::AssignmentTargetWithDefault(target) => Some(&target.init),
            AstKind::ForInStatement(statement) => Some(&statement.right),
            AstKind::ForOfStatement(statement) => Some(&statement.right),
            _ => None,
        };
        // A member on the right side is its own `right`, which is no object
        if let Some(right) = right {
            self.check_value(right, ctx);
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxSortDefaultProps>();
}
