use cow_utils::CowUtils;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{TSType, TSTypeOperatorOperator},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    AstNode,
    context::LintContext,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoTypeAlias(Box<Config>);

/// Value of an option that is either on or off.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Simple {
    Always,
    #[default]
    Never,
}

/// Value of an option that can also allow a type only inside unions or intersections.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum Expanded {
    Always,
    #[default]
    Never,
    InUnions,
    InIntersections,
    InUnionsAndIntersections,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
#[expect(clippy::struct_field_names, reason = "the original names every option `allow…`")]
pub struct Config {
    /// Whether to allow direct one-to-one type aliases.
    allow_aliases: Expanded,
    /// Whether to allow type aliases for callbacks.
    allow_callbacks: Simple,
    /// Whether to allow type aliases for conditional types.
    allow_conditional_types: Simple,
    /// Whether to allow type aliases with constructors.
    allow_constructors: Simple,
    /// Whether to allow type aliases with generic types.
    allow_generics: Simple,
    /// Whether to allow type aliases with object literal types.
    allow_literals: Expanded,
    /// Whether to allow type aliases with mapped types.
    allow_mapped_types: Expanded,
    /// Whether to allow type aliases with tuple types.
    allow_tuple_types: Expanded,
}

/// Union or intersection that a type is a member of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Composition {
    Union,
    Intersection,
}

/// A type on the right of `=` that is neither a union nor an intersection.
#[derive(Clone, Copy)]
struct Member<'a, 'b> {
    node: &'b TSType<'a>,
    composition: Option<Composition>,
}

/// Splits unions and intersections into their members, which the rule checks one by one.
fn collect_members<'a, 'b>(
    node: &'b TSType<'a>,
    composition: Option<Composition>,
    members: &mut Vec<Member<'a, 'b>>,
) {
    let node = node.without_parenthesized();
    let (types, composition) = match node {
        TSType::TSUnionType(union) => (&union.types, Composition::Union),
        TSType::TSIntersectionType(intersection) => {
            (&intersection.types, Composition::Intersection)
        }
        _ => return members.push(Member { node, composition }),
    };
    for node in types {
        collect_members(node, Some(composition), members);
    }
}

/// Whether a type is one that only names another type, which `allowAliases` covers.
fn is_alias_type(node: &TSType) -> bool {
    matches!(
        node,
        TSType::TSArrayType(_)
            | TSType::TSImportType(_)
            | TSType::TSIndexedAccessType(_)
            | TSType::TSLiteralType(_)
            | TSType::TSTemplateLiteralType(_)
            | TSType::TSTypeQuery(_)
            | TSType::TSTypeReference(_)
    )
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows type aliases, except for the kinds that the options allow.
    ///
    /// ### Why is this bad?
    ///
    /// Some code bases want every named shape to be an `interface`, which can be extended.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// type Name = string;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// interface Person {
    ///   name: string;
    /// }
    /// ```
    NoTypeAlias,
    typescript,
    restriction,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow type aliases.",
);

impl Rule for NoTypeAlias {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::TSTypeAliasDeclaration(alias) = node.kind() else { return };
        let mut members = Vec::new();
        collect_members(&alias.type_annotation, None, &mut members);
        // A single member counts as the whole alias, even behind a leading `|`
        let is_top_level = members.len() == 1;
        for member in members {
            self.check(member, is_top_level, ctx);
        }
    }
}

impl NoTypeAlias {
    /// Reports one member of an alias, if the option of its kind does not allow it here.
    fn check<'a>(&self, member: Member<'a, '_>, is_top_level: bool, ctx: &LintContext<'a>) {
        let config = &self.0;
        let Member { node, composition } = member;
        let simple = |option: Simple, label| (option == Simple::Never).then_some(label);
        let expanded = |option: Expanded, label| {
            let composed = composition.filter(|_| !is_top_level);
            let is_allowed = match option {
                Expanded::Always => true,
                Expanded::Never => false,
                Expanded::InUnions => composed == Some(Composition::Union),
                Expanded::InIntersections => composed == Some(Composition::Intersection),
                Expanded::InUnionsAndIntersections => composed.is_some(),
            };
            (!is_allowed).then_some(label)
        };
        let is_tuple = match node {
            TSType::TSTupleType(_) => true,
            TSType::TSTypeOperatorType(operator) => {
                operator.operator != TSTypeOperatorOperator::Unique
                    && matches!(
                        operator.type_annotation.without_parenthesized(),
                        TSType::TSTupleType(_)
                    )
            }
            _ => false,
        };
        let is_alias = match node {
            TSType::TSTypeOperatorType(operator) => match operator.operator {
                TSTypeOperatorOperator::Keyof => true,
                TSTypeOperatorOperator::Readonly => {
                    is_alias_type(operator.type_annotation.without_parenthesized())
                }
                TSTypeOperatorOperator::Unique => false,
            },
            // `this` is no keyword type in ESTree, so it falls through to the unhandled ones
            TSType::TSAnyKeyword(_)
            | TSType::TSBigIntKeyword(_)
            | TSType::TSBooleanKeyword(_)
            | TSType::TSIntrinsicKeyword(_)
            | TSType::TSNeverKeyword(_)
            | TSType::TSNullKeyword(_)
            | TSType::TSNumberKeyword(_)
            | TSType::TSObjectKeyword(_)
            | TSType::TSStringKeyword(_)
            | TSType::TSSymbolKeyword(_)
            | TSType::TSUndefinedKeyword(_)
            | TSType::TSUnknownKeyword(_)
            | TSType::TSVoidKeyword(_) => true,
            _ => is_alias_type(node),
        };

        let label = match node {
            TSType::TSFunctionType(_) => simple(config.allow_callbacks, "Callbacks"),
            TSType::TSConditionalType(_) => {
                simple(config.allow_conditional_types, "Conditional types")
            }
            TSType::TSConstructorType(_) => simple(config.allow_constructors, "Constructors"),
            TSType::TSTypeLiteral(_) => expanded(config.allow_literals, "Literals"),
            TSType::TSMappedType(_) => expanded(config.allow_mapped_types, "Mapped types"),
            _ if is_tuple => expanded(config.allow_tuple_types, "Tuple Types"),
            TSType::TSTypeReference(reference) if reference.type_arguments.is_some() => {
                simple(config.allow_generics, "Generics")
            }
            _ if is_alias => expanded(config.allow_aliases, "Aliases"),
            _ => Some("Unhandled"),
        };
        let Some(label) = label else { return };

        let message = match composition.filter(|_| !is_top_level) {
            Some(composition) => {
                let composition = match composition {
                    Composition::Union => "union",
                    Composition::Intersection => "intersection",
                };
                format!("{label} in {composition} types are not allowed.")
            }
            None => format!("Type {} are not allowed.", label.cow_to_lowercase()),
        };
        ctx.diagnostic(OxcDiagnostic::warn(message).with_label(node.span()));
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoTypeAlias>();
}
