use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;
use unicode_segmentation::UnicodeSegmentation;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ecma_regex::EcmaRegex,
        eslint_a::{NameParent, identifiers_of, is_import_attribute_key, name_places},
        estree_nodes::parent,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct IdLength(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Shortest name that is allowed. Defaults to 2.
    min: Option<i64>,
    /// Longest name that is allowed. No limit by default.
    max: Option<i64>,
    /// Names that are allowed whatever their length.
    exceptions: FxHashSet<String>,
    /// Regular expressions for more such names.
    #[serde(deserialize_with = "deserialize_patterns")]
    #[schemars(with = "Vec<String>")]
    exception_patterns: Vec<EcmaRegex>,
    /// Whether property names are checked.
    properties: Properties,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Properties {
    #[default]
    Always,
    Never,
}

/// Reads `exceptionPatterns` as JavaScript regular expressions.
fn deserialize_patterns<'de, D>(deserializer: D) -> Result<Vec<EcmaRegex>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Vec::<String>::deserialize(deserializer)?
        .iter()
        .map(|pattern| EcmaRegex::new(pattern, "u").map_err(serde::de::Error::custom))
        .collect()
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires identifiers to have a length between `min` and `max`.
    ///
    /// ### Why is this bad?
    ///
    /// Very short names say little, and very long ones are hard to read.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule with the default minimum of 2:
    /// ```js
    /// const x = 5;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const count = 5;
    /// ```
    IdLength,
    eslint,
    style,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce minimum and maximum identifier lengths.",
);

/// Whether an assignment writes to the member, directly or through an object pattern.
fn is_written<'a>(member: &AstNode<'a>, ctx: &LintContext<'a>) -> bool {
    let around = parent(member.id(), ctx);
    match around.kind() {
        AstKind::AssignmentExpression(assignment) => assignment.left.span() == member.span(),
        // `({ a: x.y } = z)`
        AstKind::AssignmentTargetPropertyProperty(property) => {
            if property.binding.span() != member.span() {
                return false;
            }
            let pattern = parent(around.id(), ctx);
            let left = match parent(pattern.id(), ctx).kind() {
                AstKind::AssignmentExpression(assignment) => assignment.left.span(),
                AstKind::AssignmentTargetWithDefault(target) => target.binding.span(),
                AstKind::ForInStatement(statement) => statement.left.span(),
                AstKind::ForOfStatement(statement) => statement.left.span(),
                _ => return false,
            };
            left == pattern.span()
        }
        _ => false,
    }
}

/// Whether the rule looks at a name in this place.
fn is_checked<'a>(
    parent_of_name: &NameParent<'_, 'a>,
    name: &str,
    checks_properties: bool,
    ctx: &LintContext<'a>,
) -> bool {
    match parent_of_name {
        NameParent::Member { member, is_computed } => {
            !is_computed && checks_properties && is_written(member, ctx)
        }
        NameParent::AssignmentPattern { is_left } => *is_left,
        NameParent::VariableDeclarator { is_id } => *is_id,
        NameParent::PatternProperty(property) => {
            let is_same = property.value_name == property.key_name;
            if property.is_key { is_same && checks_properties } else { !is_same }
        }
        NameParent::LiteralProperty { is_computed, key_name, .. } => {
            checks_properties && !is_computed && *key_name == Some(name)
        }
        NameParent::ImportSpecifier { is_local, local, imported } => *is_local && local != imported,
        NameParent::ImportBinding
        | NameParent::RestElement
        | NameParent::FunctionDeclaration
        | NameParent::FunctionExpression
        | NameParent::ArrowFunctionExpression
        | NameParent::ClassDeclaration
        | NameParent::MethodDefinition
        | NameParent::PropertyDefinition
        | NameParent::CatchClause
        | NameParent::ArrayPattern => true,
        NameParent::CallOrNew | NameParent::Other => false,
    }
}

impl Rule for IdLength {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext) {
        let config = &*self.0;
        let min = config.min.unwrap_or(2);
        let max = config.max.unwrap_or(i64::MAX);
        let checks_properties = config.properties == Properties::Always;
        let mut reported: FxHashSet<Span> = FxHashSet::default();
        for node in ctx.nodes() {
            for identifier in identifiers_of(node, ctx) {
                let name = identifier.name;
                // A grapheme takes at least one byte, and plain ASCII one each
                let length =
                    if name.is_ascii() { name.len() } else { name.graphemes(true).count() };
                let length = i64::try_from(length).unwrap_or(i64::MAX);
                let is_short = length < min;
                if !(is_short || length > max)
                    || config.exceptions.contains(name)
                    || config.exception_patterns.iter().any(|pattern| pattern.is_match(name))
                    || reported.contains(&identifier.span)
                {
                    continue;
                }
                // Import attribute keys are picked by the module loader
                let is_counted = name_places(node, ctx).iter().any(|place| {
                    is_checked(&place.parent, name, checks_properties, ctx)
                        && !(matches!(place.parent, NameParent::LiteralProperty { .. })
                            && is_import_attribute_key(node, ctx))
                });
                if !is_counted {
                    continue;
                }
                reported.insert(identifier.span);
                let hash = if identifier.is_private { "#" } else { "" };
                let message = if is_short {
                    format!("Identifier name '{hash}{name}' is too short (< {min}).")
                } else {
                    format!("Identifier name '{hash}{name}' is too long (> {max}).")
                };
                ctx.diagnostic(OxcDiagnostic::warn(message).with_label(identifier.span));
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<IdLength>();
}
