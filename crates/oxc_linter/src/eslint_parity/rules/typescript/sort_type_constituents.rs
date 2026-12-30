use std::cmp::Ordering;

use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::TSType};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::typescript_a::{compare_base_numeric, compare_code_units},
    fixer::{RuleFix, RuleFixer},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct SortTypeConstituents(Box<Config>);

/// Kind of a type, which `groupOrder` sorts by before the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Group {
    Conditional,
    Function,
    Import,
    Intersection,
    Keyword,
    Nullish,
    Literal,
    Named,
    Object,
    Operator,
    Tuple,
    Union,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Whether to sort using case sensitive string comparisons.
    case_sensitive: bool,
    /// Whether to check intersection types (`&`).
    check_intersections: bool,
    /// Whether to check union types (`|`).
    check_unions: bool,
    /// Ordering of the groups.
    group_order: Vec<Group>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            case_sensitive: false,
            check_intersections: true,
            check_unions: true,
            group_order: vec![
                Group::Named,
                Group::Keyword,
                Group::Operator,
                Group::Literal,
                Group::Function,
                Group::Import,
                Group::Conditional,
                Group::Object,
                Group::Tuple,
                Group::Intersection,
                Group::Union,
                Group::Nullish,
            ],
        }
    }
}

/// Group of a type, or `None` for one that the original gives no group.
fn group_of(node: &TSType) -> Option<Group> {
    Some(match node {
        TSType::TSConditionalType(_) => Group::Conditional,
        TSType::TSConstructorType(_) | TSType::TSFunctionType(_) => Group::Function,
        TSType::TSImportType(_) => Group::Import,
        TSType::TSIntersectionType(_) => Group::Intersection,
        TSType::TSAnyKeyword(_)
        | TSType::TSBigIntKeyword(_)
        | TSType::TSBooleanKeyword(_)
        | TSType::TSNeverKeyword(_)
        | TSType::TSNumberKeyword(_)
        | TSType::TSObjectKeyword(_)
        | TSType::TSStringKeyword(_)
        | TSType::TSSymbolKeyword(_)
        | TSType::TSThisType(_)
        | TSType::TSUnknownKeyword(_)
        | TSType::TSIntrinsicKeyword(_) => Group::Keyword,
        TSType::TSNullKeyword(_) | TSType::TSUndefinedKeyword(_) | TSType::TSVoidKeyword(_) => {
            Group::Nullish
        }
        TSType::TSLiteralType(_) | TSType::TSTemplateLiteralType(_) => Group::Literal,
        TSType::TSArrayType(_)
        | TSType::TSIndexedAccessType(_)
        | TSType::TSInferType(_)
        | TSType::TSTypeReference(_) => Group::Named,
        TSType::TSMappedType(_) | TSType::TSTypeLiteral(_) => Group::Object,
        TSType::TSTypeOperatorType(_) | TSType::TSTypeQuery(_) => Group::Operator,
        TSType::TSTupleType(_) => Group::Tuple,
        TSType::TSUnionType(_) => Group::Union,
        _ => return None,
    })
}

/// One type of a union or an intersection, with what it sorts by.
struct Constituent<'a, 'b> {
    node: &'b TSType<'a>,
    /// Source text without the parentheses around the type.
    text: &'a str,
    group: usize,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires the types of a union or an intersection to be sorted.
    ///
    /// ### Why is this bad?
    ///
    /// Types in no order are hard to scan, and two changes to the same list tend to conflict.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// type T = B | A;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// type T = A | B;
    /// ```
    SortTypeConstituents,
    typescript,
    style,
    tokens,
    fix_suggestion,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce constituents of a type union or intersection to be sorted.",
);

impl Rule for SortTypeConstituents {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let (span, types, is_intersection) = match node.kind() {
            AstKind::TSUnionType(union) if self.0.check_unions => (union.span, &union.types, false),
            AstKind::TSIntersectionType(intersection) if self.0.check_intersections => {
                (intersection.span, &intersection.types, true)
            }
            _ => return,
        };
        if types.len() < 2 {
            return;
        }
        let source: Vec<Constituent<'a, '_>> = types
            .iter()
            .map(|node| {
                let node = node.without_parenthesized();
                let group = group_of(node)
                    .and_then(|group| self.0.group_order.iter().position(|&other| other == group))
                    .unwrap_or(usize::MAX);
                Constituent { node, text: ctx.source_range(node.span()), group }
            })
            .collect();
        let order = |a: &Constituent, b: &Constituent| {
            a.group.cmp(&b.group).then_with(|| self.compare_texts(a.text, b.text))
        };
        // A stable sort changes nothing when every neighbor is in order already
        if source.windows(2).all(|pair| order(&pair[0], &pair[1]) != Ordering::Greater) {
            return;
        }

        let kind = if is_intersection { "Intersection" } else { "Union" };
        // ESTree has no node for the parentheses around a type
        let parent = ctx
            .nodes()
            .ancestor_kinds(node.id())
            .find(|kind| !matches!(kind, AstKind::TSParenthesizedType(_)));
        let message = match parent {
            Some(AstKind::TSTypeAliasDeclaration(alias)) => {
                format!("{kind} type {} constituents must be sorted.", alias.id.name)
            }
            _ => format!("{kind} type constituents must be sorted."),
        };
        let diagnostic = OxcDiagnostic::warn(message).with_label(span);

        let source_code = ctx.source_code();
        let has_comments = source.iter().any(|constituent| {
            let around = constituent.node.span();
            !source_code.comments_before(around.start).is_empty()
                || !source_code.comments_after(around.end).is_empty()
        });
        let mut expected: Vec<&Constituent> = source.iter().collect();
        expected.sort_by(|a, b| order(a, b));
        if has_comments {
            // Sorting would drop the comments, so it is only offered
            ctx.diagnostic_with_suggestion(diagnostic, |fixer| {
                sorted_fix(fixer, span, &expected, is_intersection)
                    .with_message("Sort constituents of type (removes all comments).")
            });
        } else {
            ctx.diagnostic_with_fix(diagnostic, |fixer| {
                sorted_fix(fixer, span, &expected, is_intersection)
            });
        }
    }
}

impl SortTypeConstituents {
    /// Order of two types of one group, which `run` sorts by.
    fn compare_texts(&self, a: &str, b: &str) -> Ordering {
        if self.0.case_sensitive {
            return compare_code_units(a, b);
        }
        compare_base_numeric(a, b).then_with(|| compare_code_units(a, b))
    }
}

/// Writes the types in their sorted order over the whole union or intersection.
fn sorted_fix(
    fixer: RuleFixer,
    span: Span,
    expected: &[&Constituent],
    is_intersection: bool,
) -> RuleFix {
    let mut sorted = String::new();
    for (index, constituent) in expected.iter().enumerate() {
        if index > 0 {
            sorted.push_str(if is_intersection { " & " } else { " | " });
        }
        let needs_parentheses = match constituent.node {
            TSType::TSFunctionType(_)
            | TSType::TSConstructorType(_)
            | TSType::TSConditionalType(_) => true,
            TSType::TSUnionType(_) => is_intersection || constituent.text.starts_with('|'),
            TSType::TSIntersectionType(_) => constituent.text.starts_with('&'),
            _ => false,
        };
        if needs_parentheses {
            sorted.push('(');
            sorted.push_str(constituent.text);
            sorted.push(')');
        } else {
            sorted.push_str(constituent.text);
        }
    }
    fixer.replace(span, sorted)
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<SortTypeConstituents>();
}
