use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use oxc_ast::{AstKind, ast::*};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::{Kind, Token};
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_type_aware::checker::{LiteralValue, TypeFlags};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ts_api_utils::{is_type_flag_set, union_constituents},
        type_utils::{is_builtin_symbol_like, is_builtin_symbol_like_recurser, is_number_like},
        typescript::{
            constrained_type_of, estree_parent_node, get_static_member_access_value,
            get_static_string, has_side_effect, is_assignee, is_parenthesized, is_same_expression,
            unparenthesized,
        },
        typescript_wrapping_fixer::is_strong_precedence_node,
    },
    fixer::RuleFixer,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct PreferAt(Config);

#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Whether to skip values that can change something when they are read, such as `f()`.
    pub ignore_side_effects: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Asks for `.at(-1)` in place of `array[array.length - 1]`.
    ///
    /// ### Why is this bad?
    ///
    /// The long form names the array twice. If someone changes one of the names, the code reads
    /// from the wrong place.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// declare const items: string[];
    /// const last = items[items.length - 1];
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// declare const items: string[];
    /// const last = items.at(-1);
    /// ```
    PreferAt,
    typescript,
    nursery,
    suggestion,
    tokens,
    types,
    config = Config,
    version = "1.100.0",
    short_description =
        "Enforce using `.at()` with a negative index over subtracting from `.length`.",
);

const BUILTIN_INDEXED_TYPES: [&str; 15] = [
    "Array",
    "BigInt64Array",
    "BigUint64Array",
    "Float16Array",
    "Float32Array",
    "Float64Array",
    "Int16Array",
    "Int32Array",
    "Int8Array",
    "ReadonlyArray",
    "String",
    "Uint16Array",
    "Uint32Array",
    "Uint8Array",
    "Uint8ClampedArray",
];

impl Rule for PreferAt {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn to_configuration(&self) -> Option<Result<serde_json::Value, serde_json::Error>> {
        Some(serde_json::to_value(&self.0))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::ComputedMemberExpression(member) = node.kind() else { return };
        let Expression::BinaryExpression(index) = unparenthesized(&member.expression) else {
            return;
        };
        if index.operator != BinaryOperator::Subtraction {
            return;
        }
        let object = unparenthesized(&member.object);
        let offset = unparenthesized(&index.right);
        let length = skip_wrappers(&index.left);
        let Some(measured) = length.object else { return };
        if !length.is_length(ctx)
            || !is_same_value(object, measured, ctx)
            || self.0.ignore_side_effects && has_side_effect(object)
            || is_assignee(node.id(), ctx)
            || !can_be_positive_integer(offset, ctx)
            || !is_builtin_with_at(object, ctx)
        {
            return;
        }

        let source = ctx.source_code();
        let Some(bracket) = source.token_after_of(object.span().end, Kind::LBrack) else { return };
        let mut argument = String::new();
        for comment in source.comments_in(member.span) {
            let is_around_offset =
                comment.span.end <= offset.span().start || comment.span.start >= offset.span().end;
            if comment.span.start > bracket.start() && is_around_offset {
                argument.push_str(source.text_of(comment.span));
                argument.push(if comment.is_line() { '\n' } else { ' ' });
            }
        }
        let text = source.text_of(offset.span());
        argument.push('-');
        if is_strong_precedence_node(AstKind::from_expression(offset)) {
            argument.push_str(text);
        } else {
            argument.extend(["(", text, ")"]);
        }
        let dot = if member.optional { "" } else { "." };
        let before = source.text_of(Span::new(member.span.start, bracket.start()));
        let mut code = format!("{before}{dot}at({argument})");
        // `new array.at(-1)()` would read as `(new array.at(-1))()`
        if is_in_new_callee(node.id(), ctx) {
            code = format!("({code})");
        }
        let fixer = RuleFixer::new(crate::fixer::FixKind::Suggestion, ctx);
        ctx.diagnostic_with_suggestions(
            OxcDiagnostic::warn(
                "Prefer using `.at()` with a negative index over subtracting from `.length`.",
            )
            .with_label(member.span),
            [fixer
                .replace(member.span, code)
                .with_message("Use `.at()` with a negative index instead.")],
        );
    }
}

/// A member access inside of `?.` and `!`, as in `a?.b.length` and `a.length!`.
struct LengthAccess<'a> {
    member: Option<&'a Expression<'a>>,
    chained: Option<&'a ChainElement<'a>>,
    object: Option<&'a Expression<'a>>,
}

fn skip_wrappers<'a>(expression: &'a Expression<'a>) -> LengthAccess<'a> {
    match unparenthesized(expression) {
        Expression::TSNonNullExpression(it) => skip_wrappers(&it.expression),
        Expression::ChainExpression(it) => match &it.expression {
            ChainElement::TSNonNullExpression(it) => skip_wrappers(&it.expression),
            element => LengthAccess {
                member: None,
                chained: Some(element),
                object: element.as_member_expression().map(|it| unparenthesized(it.object())),
            },
        },
        member => LengthAccess {
            member: Some(member),
            chained: None,
            object: member.as_member_expression().map(|it| unparenthesized(it.object())),
        },
    }
}

impl<'a> LengthAccess<'a> {
    fn is_length(&self, ctx: &LintContext<'a>) -> bool {
        match (self.member, self.chained) {
            (Some(Expression::PrivateFieldExpression(_)), _) => false,
            (Some(member), _) => {
                get_static_member_access_value(member, ctx).as_deref() == Some("length")
            }
            (_, Some(ChainElement::StaticMemberExpression(it))) => it.property.name == "length",
            (_, Some(ChainElement::ComputedMemberExpression(it))) => {
                get_static_string(&it.expression, ctx).as_deref() == Some("length")
            }
            _ => false,
        }
    }
}

/// Whether two expressions are the same code. `a?.b`, `a!.b` and `a.b` count as equal, because
/// `.at()` stops in the same places.
fn is_same_value<'a>(a: &'a Expression<'a>, b: &'a Expression<'a>, ctx: &LintContext<'a>) -> bool {
    let source = ctx.source_code();
    let comparable = |expression: &'a Expression<'a>| {
        let tokens = source.tokens_in(expression.span());
        let mut values = Vec::with_capacity(tokens.len());
        for (index, token) in tokens.iter().enumerate() {
            match token.kind() {
                // `a!` ends behind an operand, and `!a` starts in front of one
                Kind::Bang if index > 0 && ends_operand(tokens[index - 1].kind()) => {}
                Kind::QuestionDot => {
                    let next = tokens.get(index + 1).map(Token::kind);
                    if !matches!(next, Some(Kind::LBrack | Kind::LParen)) {
                        values.push(".");
                    }
                }
                _ => values.push(source.value(token)),
            }
        }
        values
    };
    comparable(a) == comparable(b)
}

fn ends_operand(kind: Kind) -> bool {
    matches!(kind, Kind::RParen | Kind::RBrack | Kind::RCurly | Kind::Bang)
        || kind.is_identifier_name()
            && !matches!(
                kind,
                Kind::Typeof
                    | Kind::Void
                    | Kind::Await
                    | Kind::Delete
                    | Kind::In
                    | Kind::Instanceof
                    | Kind::Return
            )
        || kind.is_literal()
        || matches!(
            kind,
            Kind::PrivateIdentifier | Kind::TemplateTail | Kind::NoSubstitutionTemplate | Kind::Str
        )
}

/// Whether `-offset` means the same to `.at()`. `.at(-0)` gives the first element.
fn can_be_positive_integer<'a>(offset: &'a Expression<'a>, ctx: &LintContext<'a>) -> bool {
    let ty = constrained_type_of(ctx.types(), offset);
    is_number_like(ty)
        && union_constituents(&ty).iter().all(|part| {
            !is_type_flag_set(*part, TypeFlags::NumberLiteral)
                || matches!(part.as_literal_type().value(),
                    Some(LiteralValue::Number(it)) if it.0 > 0.0 && it.0.fract() == 0.0 && it.0.is_finite())
        })
}

fn is_builtin_with_at<'a>(object: &'a Expression<'a>, ctx: &LintContext<'a>) -> bool {
    let types = ctx.types();
    let ty = constrained_type_of(types, object);
    let mut checker = types.checker();
    let checker = &mut *checker;
    let ty = checker.get_non_nullable_type(ty);
    // Older library files have no `.at()`
    checker.get_property_of_type(ty, "at").is_some()
        && is_builtin_symbol_like_recurser(checker, ty, &mut |checker, part| {
            Some(
                is_type_flag_set(part, TypeFlags::StringLike)
                    || part.is_tuple_type()
                    || is_builtin_symbol_like(types.program, checker, part, &BUILTIN_INDEXED_TYPES),
            )
        })
}

fn is_in_new_callee(node: NodeId, ctx: &LintContext<'_>) -> bool {
    if is_parenthesized(node, ctx) {
        return false;
    }
    let parent = estree_parent_node(node, ctx);
    let is_object = match parent.kind() {
        AstKind::NewExpression(it) => return is_same_expression(&it.callee, node),
        AstKind::StaticMemberExpression(it) => is_same_expression(&it.object, node),
        AstKind::ComputedMemberExpression(it) => is_same_expression(&it.object, node),
        AstKind::PrivateFieldExpression(it) => is_same_expression(&it.object, node),
        AstKind::TaggedTemplateExpression(_) | AstKind::TSNonNullExpression(_) => true,
        _ => false,
    };
    is_object && is_in_new_callee(parent.id(), ctx)
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferAt>();
}
