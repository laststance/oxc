use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        Argument, AssignmentTargetProperty, BindingProperty, Expression, ObjectExpression,
        ObjectPropertyKind,
    },
};
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ast_utils::get_static_property_name,
        sort_keys_custom_order::{Member, Sorting, check_order, is_ignored},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct ObjectKeys(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Keys that come first, in this order.
    ordered_keys: Vec<String>,
    /// Order of the other keys.
    sorting: Sorting,
    /// Globs for files to skip, from the folder that the linter runs in.
    ignore: Vec<String>,
    /// Whether to fix an object whose values could have side effects.
    autofix: Autofix,
    /// Other settings for objects in certain places. The first match wins.
    selectors: Vec<Selector>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Autofix {
    /// Only fix when sorting cannot change what the code does.
    Safe,
    #[default]
    Unsafe,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Selector {
    ordered_keys: Option<Vec<String>>,
    sorting: Option<Sorting>,
    #[serde(default)]
    mode: Mode,
    target: Target,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Mode {
    /// Only the object that the target holds.
    #[default]
    Direct,
    /// Also the objects inside it.
    Recursive,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase", deny_unknown_fields)]
struct Target {
    r#type: TargetType,
    name: String,
    /// Which argument of the function, from 0. Any of them without this.
    argument: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum TargetType {
    Property,
    Function,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires object keys to be sorted: the keys in `orderedKeys` first, then the rest.
    ///
    /// ### Why is this bad?
    ///
    /// Keys in no order take longer to find and cause more merge conflicts.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const point = { y: 2, x: 1 };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const point = { x: 1, y: 2 };
    /// ```
    ObjectKeys,
    sort_keys_custom_order,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Require object keys to be sorted in a custom order.",
);

impl Rule for ObjectKeys {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once<'a>(&self, ctx: &LintContext<'a>) {
        if is_ignored(&self.0.ignore, ctx) {
            return;
        }
        for node in ctx.nodes() {
            match node.kind() {
                AstKind::ObjectExpression(object) => self.check_object(object, node, ctx),
                // Patterns ignore the selectors
                AstKind::ObjectPattern(pattern) => {
                    let members = pattern.properties.iter().map(binding_member);
                    self.check_pattern(members, pattern.rest.as_deref().map(GetSpan::span), ctx);
                }
                AstKind::ObjectAssignmentTarget(pattern) => {
                    let members = pattern.properties.iter().map(assignment_member);
                    self.check_pattern(members, pattern.rest.as_deref().map(GetSpan::span), ctx);
                }
                _ => {}
            }
        }
    }
}

fn binding_member(property: &BindingProperty<'_>) -> Member {
    Member { name: get_static_property_name(&property.key), span: property.span }
}

fn assignment_member(property: &AssignmentTargetProperty<'_>) -> Member {
    match property {
        AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(property) => {
            Member { name: Some(property.binding.name.to_string()), span: property.span }
        }
        AssignmentTargetProperty::AssignmentTargetPropertyProperty(property) => {
            Member { name: get_static_property_name(&property.name), span: property.span }
        }
    }
}

impl ObjectKeys {
    fn check_pattern(
        &self,
        members: impl Iterator<Item = Member>,
        rest: Option<Span>,
        ctx: &LintContext<'_>,
    ) {
        let rest = rest.map(|span| Member { name: None, span });
        check_order(
            members.chain(rest),
            "object",
            &self.0.ordered_keys,
            self.0.sorting,
            self.0.autofix != Autofix::Safe,
            ctx,
        );
    }

    fn check_object<'a>(
        &self,
        object: &ObjectExpression<'a>,
        node: &AstNode<'a>,
        ctx: &LintContext<'a>,
    ) {
        let selector = self.selector(node, ctx);
        let ordered_keys = selector
            .and_then(|selector| selector.ordered_keys.as_ref())
            .unwrap_or(&self.0.ordered_keys);
        let sorting = selector.and_then(|selector| selector.sorting).unwrap_or(self.0.sorting);
        let fixable = self.0.autofix != Autofix::Safe || has_plain_values(object);
        let members = object.properties.iter().map(|property| match property {
            ObjectPropertyKind::ObjectProperty(property) => {
                Member { name: get_static_property_name(&property.key), span: property.span }
            }
            ObjectPropertyKind::MethodProperty(method) => {
                Member { name: get_static_property_name(&method.key), span: method.span }
            }
            ObjectPropertyKind::SpreadProperty(spread) => Member { name: None, span: spread.span },
        });
        check_order(members, "object", ordered_keys, sorting, fixable, ctx);
    }

    /// The first selector whose target holds the object, seen from the object outwards.
    fn selector<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) -> Option<&Selector> {
        if self.0.selectors.is_empty() {
            return None;
        }
        let mut child = node.kind().span();
        let mut direct = true;
        let mut id: NodeId = node.id();
        for parent in ctx.nodes().ancestors(node.id()) {
            let from = id;
            id = parent.id();
            match parent.kind() {
                // ESTree has no parentheses, and type wrappers are looked through
                AstKind::ParenthesizedExpression(_) => continue,
                AstKind::TSAsExpression(_)
                | AstKind::TSSatisfiesExpression(_)
                | AstKind::TSNonNullExpression(_)
                | AstKind::TSTypeAssertion(_) => {
                    child = parent.kind().span();
                    continue;
                }
                // ESTree puts an `AssignmentPattern` between `a = …` and its property
                AstKind::AssignmentTargetPropertyIdentifier(property)
                    if property.init.is_some() && ctx.nodes().kind(from).span() == child =>
                {
                    direct = false;
                }
                _ => {}
            }
            let found = self.0.selectors.iter().find(|selector| {
                (direct || selector.mode == Mode::Recursive)
                    && holds(parent.kind(), child, &selector.target)
            });
            if found.is_some() {
                return found;
            }
            direct = false;
            child = parent.kind().span();
        }
        None
    }
}

/// Whether `target` names `parent` and `child` is the value it holds.
fn holds(parent: AstKind<'_>, child: Span, target: &Target) -> bool {
    let is_child = |expression: &Expression<'_>| expression.without_parentheses().span() == child;
    if target.r#type == TargetType::Property {
        let (key, is_value) = match parent {
            AstKind::ObjectProperty(property) => (&property.key, is_child(&property.value)),
            AstKind::ObjectMethodProperty(method) => (&method.key, method.value.span == child),
            AstKind::BindingProperty(property) => (&property.key, property.value.span() == child),
            AstKind::AssignmentTargetPropertyProperty(property) => {
                (&property.name, property.binding.span() == child)
            }
            // `({ a = 1 } = b)`, whose value is the pattern around `1`
            AstKind::AssignmentTargetPropertyIdentifier(property) => {
                return property.init.is_some() && property.binding.name == target.name.as_str();
            }
            _ => return false,
        };
        return is_value && get_static_property_name(key).is_some_and(|name| name == target.name);
    }
    let AstKind::CallExpression(call) = parent else { return false };
    if callee_name(&call.callee).is_none_or(|name| name != target.name) {
        return false;
    }
    let is_argument = |argument: &Argument<'_>| match argument.as_expression() {
        Some(expression) => is_child(expression),
        None => argument.span() == child,
    };
    match target.argument {
        None => call.arguments.iter().any(is_argument),
        Some(index) => call.arguments.get(index).is_some_and(is_argument),
    }
}

/// `foo` or `foo.bar`, for a callee written with names only.
fn callee_name(callee: &Expression<'_>) -> Option<String> {
    match callee.without_parentheses() {
        Expression::Identifier(identifier) => Some(identifier.name.to_string()),
        Expression::StaticMemberExpression(member) => {
            Some(format!("{}.{}", callee_name(&member.object)?, member.property.name))
        }
        _ => None,
    }
}

/// Whether every value of the object can move without running code in another order.
fn has_plain_values(object: &ObjectExpression<'_>) -> bool {
    object.properties.iter().all(|property| match property {
        ObjectPropertyKind::ObjectProperty(property) => is_plain(&property.value),
        // A method is a function, and spreads are not looked at
        _ => true,
    })
}

fn is_plain(value: &Expression<'_>) -> bool {
    match value.without_parentheses() {
        Expression::StringLiteral(_)
        | Expression::NumericLiteral(_)
        | Expression::BooleanLiteral(_)
        | Expression::NullLiteral(_)
        | Expression::BigIntLiteral(_)
        | Expression::RegExpLiteral(_)
        | Expression::Identifier(_)
        | Expression::FunctionExpression(_)
        | Expression::ArrowFunctionExpression(_) => true,
        Expression::TemplateLiteral(template) => template.expressions.is_empty(),
        Expression::ArrayExpression(array) => array
            .elements
            .iter()
            .all(|element| element.is_elision() || element.as_expression().is_some_and(is_plain)),
        // Inside, a spread or a computed key is not plain
        Expression::ObjectExpression(object) => {
            object.properties.iter().all(|property| match property {
                ObjectPropertyKind::ObjectProperty(property) => {
                    !property.key.is_computed() && is_plain(&property.value)
                }
                ObjectPropertyKind::MethodProperty(method) => !method.key.is_computed(),
                ObjectPropertyKind::SpreadProperty(_) => false,
            })
        }
        Expression::TSAsExpression(wrapper) => is_plain(&wrapper.expression),
        Expression::TSSatisfiesExpression(wrapper) => is_plain(&wrapper.expression),
        Expression::TSNonNullExpression(wrapper) => is_plain(&wrapper.expression),
        Expression::TSTypeAssertion(wrapper) => is_plain(&wrapper.expression),
        _ => false,
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ObjectKeys>();
}
