use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::TSTypeName};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ast_utils::is_global_name,
        ecma_regex::EcmaRegex,
        estree_nodes::{identifier_name, parent, property_name},
        identifier_names::{
            NameParent, NamePlace, identifiers_of, is_import_attribute_key, name_places,
        },
    },
    rule::{Rule, TupleRuleConfig},
};

#[derive(Debug, Default, Clone)]
pub struct IdMatch(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
struct Config(Option<String>, Option<Options>);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Options {
    /// Also checks property names.
    properties: bool,
    /// Also checks class fields.
    class_fields: bool,
    /// Checks declarations only.
    only_declarations: bool,
    /// Skips names that come from object patterns.
    ignore_destructuring: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires identifiers to match a regular expression.
    ///
    /// ### Why is this bad?
    ///
    /// Mixed naming styles make code harder to read and to search.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule with `"^[a-z]+$"`:
    /// ```js
    /// const my_name = 1;
    /// ```
    ///
    /// Examples of **correct** code for this rule with `"^[a-z]+$"`:
    /// ```js
    /// const name = 1;
    /// ```
    IdMatch,
    eslint,
    style,
    config = Config,
    version = "1.100.0",
    short_description = "Require identifiers to match a specified regular expression.",
);

/// Everything a check of one name needs.
struct Checker<'c, 'a> {
    options: Options,
    pattern: EcmaRegex,
    ctx: &'c LintContext<'a>,
}

impl<'a> Checker<'_, 'a> {
    /// Whether the name does not match the pattern of the first option.
    fn is_invalid(&self, name: &str) -> bool {
        !self.pattern.is_match(name)
    }

    /// Whether the node sits inside of an object pattern.
    fn is_in_object_pattern(&self, node: &AstNode<'a>) -> bool {
        self.ctx.nodes().ancestors(node.id()).any(|node| {
            matches!(node.kind(), AstKind::ObjectPattern(_) | AstKind::ObjectAssignmentTarget(_))
        })
    }

    /// Whether `onlyDeclarations` and calls let the name be reported.
    fn should_report(&self, parent_of_name: &NameParent, name: &str) -> bool {
        (!self.options.only_declarations
            || matches!(
                parent_of_name,
                NameParent::FunctionDeclaration | NameParent::VariableDeclarator { .. }
            ))
            && !matches!(parent_of_name, NameParent::CallOrNew)
            && self.is_invalid(name)
    }

    /// Whether the identifier in this place gets reported.
    fn check(&self, node: &AstNode<'a>, place: &NamePlace<'_, 'a>, name: &str) -> bool {
        if place.is_reference && is_global_name(name, node.id(), self.ctx) {
            return false;
        }
        if is_import_attribute_key(node, self.ctx) {
            return false;
        }
        match &place.parent {
            NameParent::Member { member, .. } => self.check_member(member, name),
            NameParent::LiteralProperty { is_key: true, is_computed: false, .. } => {
                self.options.properties && self.is_invalid(name)
            }
            NameParent::PatternProperty(property) => {
                let mut is_reported = !self.options.ignore_destructuring
                    && property.is_shorthand
                    && property.has_default
                    && self.is_invalid(name);
                let is_same = property.key_name == property.value_name;
                if !is_same && property.is_key {
                    return is_reported;
                }
                is_reported |= property.value_name.is_some()
                    && self.is_invalid(name)
                    && !(is_same && self.options.ignore_destructuring);
                is_reported || self.check_value(node, place, property.is_computed, name)
            }
            NameParent::LiteralProperty { is_computed, .. } => {
                self.check_value(node, place, *is_computed, name)
            }
            NameParent::AssignmentPattern { is_left } => {
                // The right side is never checked
                *is_left && self.check_value(node, place, false, name)
            }
            NameParent::ImportSpecifier { local, .. } => *local == name && self.is_invalid(name),
            NameParent::ImportBinding => self.is_invalid(name),
            NameParent::PropertyDefinition => self.options.class_fields && self.is_invalid(name),
            parent_of_name => self.should_report(parent_of_name, name),
        }
    }

    /// The last check of a `Property` or an `AssignmentPattern`.
    fn check_value(
        &self,
        node: &AstNode<'a>,
        place: &NamePlace<'_, 'a>,
        is_computed: bool,
        name: &str,
    ) -> bool {
        if (!self.options.properties && !is_computed)
            || (self.options.ignore_destructuring && self.is_in_object_pattern(node))
        {
            return false;
        }
        self.should_report(&place.parent, name)
    }

    /// Whether the object or property name of a member expression gets reported.
    fn check_member(&self, member: &AstNode<'a>, name: &str) -> bool {
        if !self.options.properties || !self.is_invalid(name) {
            return false;
        }
        // `a` in `a.b`, and also a property of the same name as its object
        let object = match member.kind() {
            // Of `implements a.b`
            AstKind::TSQualifiedName(member) => match &member.left {
                TSTypeName::IdentifierReference(id) => Some(id.name.as_str()),
                _ => None,
            },
            kind => {
                kind.as_member_expression_kind().and_then(|member| identifier_name(member.object()))
            }
        };
        if object == Some(name) {
            return true;
        }
        let around = parent(member.id(), self.ctx);
        let AstKind::AssignmentExpression(assignment) = around.kind() else { return false };
        let left = assignment.left.as_member_expression();
        let left_property = left.and_then(property_name);
        if left_property == Some(name) {
            return true;
        }
        !assignment.right.without_parentheses().is_member_expression()
    }
}

impl Rule for IdMatch {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext) {
        let Config(pattern, options) = &*self.0;
        // The pattern of the original without one is `^.+$`, which every name matches
        let Some(source) = pattern.as_deref() else { return };
        let Ok(pattern) = EcmaRegex::new(source, "u") else { return };
        let checker = Checker { options: options.unwrap_or_default(), pattern, ctx };
        let mut reported: FxHashSet<Span> = FxHashSet::default();
        for node in ctx.nodes() {
            for identifier in identifiers_of(node, ctx) {
                // Every check needs a name that does not match
                if !checker.is_invalid(identifier.name) || reported.contains(&identifier.span) {
                    continue;
                }
                let is_reported = if identifier.is_private {
                    let is_field = matches!(
                        ctx.nodes().parent_kind(node.id()),
                        AstKind::PropertyDefinition(property) if !property.r#type.is_abstract()
                    );
                    !is_field || checker.options.class_fields
                } else {
                    name_places(node, ctx)
                        .iter()
                        .any(|place| checker.check(node, place, identifier.name))
                };
                if !is_reported {
                    continue;
                }
                reported.insert(identifier.span);
                let hash = if identifier.is_private { "#" } else { "" };
                ctx.diagnostic(
                    OxcDiagnostic::warn(format!(
                        "Identifier '{hash}{}' does not match the pattern '{source}'.",
                        identifier.name
                    ))
                    .with_label(identifier.span),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<IdMatch>();
}
