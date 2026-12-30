use std::cmp::Ordering;

use num_bigint::BigInt;
use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use oxc_ast::{AstKind, ast::*};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_type_aware::{
    ast,
    checker::{Checker, LiteralValue, Type, TypeFlags},
    core::P,
};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        eslint_react_dom_static_value::{self, Value, static_node_value},
        ts_api_utils::{
            call_signatures, construct_signatures, get_call_signatures_of_type,
            get_property_of_type, intersection_constituents, is_boolean_literal_type,
            is_symbol_flag_set, is_true_literal_type, is_type_flag_set, is_type_parameter,
            literal_text, union_constituents,
        },
        type_utils::{
            TypeText, get_type_name, is_nullable_type, is_possibly_falsy, is_possibly_truthy,
            is_type_any_type, is_type_literal_type, is_type_unknown_type,
        },
        typescript::{
            FunctionNode, assignment_target_node, constrained_type_at, estree_parent_node,
            find_truthiness_asserted_argument, find_type_guard_asserted_argument,
            get_literal_property_names, is_array_method_call_with_predicate,
            is_no_unchecked_indexed_access, is_same_expression, is_strict_null_checks,
            report_no_strict_null_checks, unparenthesized,
        },
    },
    fixer::RuleFixer,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoUnnecessaryCondition(Config);

#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Which loops may have a condition that never changes, such as `while (true)`.
    pub allow_constant_loop_conditions: AllowConstantLoopConditions,
    /// Whether to run without `strictNullChecks`. The types are then too vague for useful reports.
    pub allow_rule_to_run_without_strict_null_checks_i_know_what_i_am_doing: bool,
    /// Whether to check calls of functions with a type predicate, such as `isString(x)`.
    pub check_type_predicates: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum AllowConstantLoopConditions {
    /// `true` is short for `always`, `false` for `never`.
    All(bool),
    Mode(LoopMode),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum LoopMode {
    Always,
    Never,
    /// `true`, `false`, `0` and `1` are fine.
    OnlyAllowedLiterals,
}

impl Default for AllowConstantLoopConditions {
    fn default() -> Self {
        Self::Mode(LoopMode::Never)
    }
}

impl AllowConstantLoopConditions {
    fn mode(&self) -> LoopMode {
        match self {
            Self::All(true) => LoopMode::Always,
            Self::All(false) => LoopMode::Never,
            Self::Mode(mode) => *mode,
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows conditions whose result the types already tell, such as `if` on an object that is
    /// always there, `?.` after a value that cannot be `null`, or `??` next to one.
    ///
    /// ### Why is this bad?
    ///
    /// Such a condition is either left over from a change, or the types are wrong. Both hide a
    /// mistake from the next reader.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// function head<T>(items: T[]) {
    ///   if (items) {
    ///     return items[0].toUpperCase();
    ///   }
    /// }
    ///
    /// const arg: 'bar' | 'baz' = 'bar';
    /// arg?.length;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// function head<T>(items: T[]) {
    ///   if (items.length) {
    ///     return items[0].toUpperCase();
    ///   }
    /// }
    ///
    /// function bar(arg?: string | null) {
    ///   return arg?.length;
    /// }
    /// ```
    NoUnnecessaryCondition,
    typescript,
    nursery,
    suggestion,
    tokens,
    types,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow conditionals where the type is always truthy or always falsy.",
);

impl Rule for NoUnnecessaryCondition {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn to_configuration(&self) -> Option<Result<serde_json::Value, serde_json::Error>> {
        Some(serde_json::to_value(&self.0))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        let is_strict = is_strict_null_checks(ctx.types());
        if !is_strict && !self.0.allow_rule_to_run_without_strict_null_checks_i_know_what_i_am_doing
        {
            report_no_strict_null_checks(ctx);
        }
        let mut conditions = Conditions {
            ctx,
            is_strict,
            is_index_checked: is_no_unchecked_indexed_access(ctx.types()),
            checked: FxHashSet::default(),
        };
        for node in ctx.nodes() {
            self.check(node.kind(), &mut conditions);
        }
    }
}

impl NoUnnecessaryCondition {
    fn check<'a>(&self, node: AstKind<'a>, conditions: &mut Conditions<'_, 'a>) {
        match node {
            AstKind::AssignmentExpression(it) => {
                let operator = match it.operator {
                    AssignmentOperator::LogicalAnd => LogicalOperator::And,
                    AssignmentOperator::LogicalOr => LogicalOperator::Or,
                    AssignmentOperator::LogicalNullish => LogicalOperator::Coalesce,
                    _ => return,
                };
                let left = assignment_target_node(&it.left);
                if operator == LogicalOperator::Coalesce {
                    conditions.check_nullish(left);
                } else {
                    conditions.check(left);
                }
                conditions.check_right_hand_side(node, left, &it.right, operator);
            }
            AstKind::LogicalExpression(it) => {
                let left = without_parentheses(&it.left);
                if it.operator == LogicalOperator::Coalesce {
                    conditions.check_nullish(left);
                } else {
                    conditions.check(left);
                    // The condition around it has reported this one already
                    if conditions.checked.contains(&it.node_id.get()) {
                        return;
                    }
                }
                conditions.check_right_hand_side(node, left, &it.right, it.operator);
            }
            AstKind::BinaryExpression(it) => {
                let (left, right) = (without_parentheses(&it.left), without_parentheses(&it.right));
                conditions.check_comparison(it.span, left, right, it.operator);
            }
            AstKind::SwitchCase(it) => {
                if let Some(test) = &it.test
                    && let AstKind::SwitchStatement(switch) =
                        conditions.ctx.nodes().parent_kind(it.node_id.get())
                {
                    let (left, right) =
                        (without_parentheses(&switch.discriminant), without_parentheses(test));
                    let operator = BinaryOperator::StrictEquality;
                    conditions.check_comparison(right.span(), left, right, operator);
                }
            }
            AstKind::ConditionalExpression(it) => conditions.check(without_parentheses(&it.test)),
            AstKind::IfStatement(it) => conditions.check(without_parentheses(&it.test)),
            AstKind::DoWhileStatement(it) => self.check_loop(&it.test, conditions),
            AstKind::WhileStatement(it) => self.check_loop(&it.test, conditions),
            AstKind::ForStatement(it) => {
                if let Some(test) = &it.test {
                    self.check_loop(test, conditions);
                }
            }
            AstKind::CallExpression(it) => {
                if self.0.check_type_predicates {
                    conditions.check_type_predicate(it);
                }
                conditions.check_array_predicate(it);
                conditions.check_optional_chain(node, "");
            }
            AstKind::StaticMemberExpression(_) | AstKind::PrivateFieldExpression(_) => {
                conditions.check_optional_chain(node, ".");
            }
            AstKind::ComputedMemberExpression(_) => conditions.check_optional_chain(node, ""),
            _ => {}
        }
    }

    fn check_loop<'a>(&self, test: &'a Expression<'a>, conditions: &mut Conditions<'_, 'a>) {
        let test = without_parentheses(test);
        let is_allowed = match self.0.allow_constant_loop_conditions.mode() {
            LoopMode::Never => false,
            LoopMode::Always => {
                let ty = conditions.type_at(test);
                is_true_literal_type(&conditions.ctx.types().checker(), ty)
            }
            #[expect(clippy::float_cmp, reason = "the original looks these up in a `Set`")]
            LoopMode::OnlyAllowedLiterals => match test {
                AstKind::BooleanLiteral(_) => true,
                AstKind::NumericLiteral(it) => it.value == 0.0 || it.value == 1.0,
                _ => false,
            },
        };
        if !is_allowed {
            conditions.check(test);
        }
    }
}

fn without_parentheses<'a>(expression: &'a Expression<'a>) -> AstKind<'a> {
    AstKind::from_expression(unparenthesized(expression))
}

/// The object of a member access, or the callee of a call. The original goes down a chain this way.
fn inner_link(node: AstKind<'_>) -> Option<AstKind<'_>> {
    Some(without_parentheses(match node {
        AstKind::StaticMemberExpression(it) => &it.object,
        AstKind::ComputedMemberExpression(it) => &it.object,
        AstKind::PrivateFieldExpression(it) => &it.object,
        AstKind::CallExpression(it) => &it.callee,
        _ => return None,
    }))
}

fn is_optional(node: AstKind<'_>) -> bool {
    match node {
        AstKind::StaticMemberExpression(it) => it.optional,
        AstKind::ComputedMemberExpression(it) => it.optional,
        AstKind::PrivateFieldExpression(it) => it.optional,
        AstKind::CallExpression(it) => it.optional,
        _ => false,
    }
}

fn chain_element<'a>(chain: &'a ChainExpression<'a>) -> AstKind<'a> {
    match &chain.expression {
        ChainElement::CallExpression(it) => AstKind::CallExpression(it),
        ChainElement::TSNonNullExpression(it) => AstKind::TSNonNullExpression(it),
        ChainElement::ComputedMemberExpression(it) => AstKind::ComputedMemberExpression(it),
        ChainElement::StaticMemberExpression(it) => AstKind::StaticMemberExpression(it),
        ChainElement::PrivateFieldExpression(it) => AstKind::PrivateFieldExpression(it),
    }
}

/// The expression in `a as B`, `<B>a`, `a satisfies B` or `a!`.
fn asserted_expression(node: AstKind<'_>) -> Option<AstKind<'_>> {
    Some(without_parentheses(match node {
        AstKind::TSAsExpression(it) => &it.expression,
        AstKind::TSNonNullExpression(it) => &it.expression,
        AstKind::TSSatisfiesExpression(it) => &it.expression,
        AstKind::TSTypeAssertion(it) => &it.expression,
        _ => return None,
    }))
}

/// Whether nothing but its truthiness is used of an expression.
fn is_only_used_for_truthiness(node: NodeId, ctx: &LintContext<'_>) -> bool {
    let parent = estree_parent_node(node, ctx);
    match parent.kind() {
        AstKind::ConditionalExpression(it) => is_same_expression(&it.test, node),
        AstKind::DoWhileStatement(it) => is_same_expression(&it.test, node),
        AstKind::IfStatement(it) => is_same_expression(&it.test, node),
        AstKind::WhileStatement(it) => is_same_expression(&it.test, node),
        AstKind::ForStatement(it) => {
            it.test.as_ref().is_some_and(|test| is_same_expression(test, node))
        }
        AstKind::LogicalExpression(it) => {
            it.operator == LogicalOperator::And && is_same_expression(&it.left, node)
                || is_only_used_for_truthiness(parent.id(), ctx)
        }
        AstKind::UnaryExpression(it) => it.operator == UnaryOperator::LogicalNot,
        _ => false,
    }
}

fn is_nullish_type(ty: P<Type>) -> bool {
    is_type_flag_set(ty, TypeFlags::Undefined | TypeFlags::Null)
}

/// Unlike `is_nullable_type`, `any` and `unknown` do not count.
fn is_possibly_nullish(ty: P<Type>) -> bool {
    let flags = TypeFlags::Undefined | TypeFlags::Null | TypeFlags::Void;
    union_constituents(&ty).iter().any(|part| is_type_flag_set(*part, flags))
}

fn is_possibly_non_nullish(ty: P<Type>) -> bool {
    let flags = TypeFlags::Undefined | TypeFlags::Null | TypeFlags::Void;
    union_constituents(&ty).iter().any(|part| !is_type_flag_set(*part, flags))
}

/// Whether the types say too little to judge a condition.
fn is_always_necessary(ty: P<Type>) -> bool {
    let flags =
        TypeFlags::Any | TypeFlags::Unknown | TypeFlags::TypeVariable | TypeFlags::Conditional;
    union_constituents(&ty).iter().any(|part| is_type_flag_set(*part, flags))
}

/// The value of a type that has only one.
fn to_static_value(checker: &Checker, ty: P<Type>) -> Option<Value> {
    if is_boolean_literal_type(ty) {
        return Some(Value::Boolean(is_true_literal_type(checker, ty)));
    }
    if ty.flags() == TypeFlags::Undefined {
        return Some(Value::Undefined);
    }
    if ty.flags() == TypeFlags::Null {
        return Some(Value::Null);
    }
    if !is_type_literal_type(ty) {
        return None;
    }
    Some(match ty.as_literal_type().value()? {
        LiteralValue::String(text) => Value::String(text.to_string()),
        LiteralValue::Number(number) => Value::Number(number.0),
        LiteralValue::Boolean(value) => Value::Boolean(value),
        LiteralValue::BigInt(it) => Value::BigInt(match (it.base10_value, it.negative) {
            // TypeScript in Go leaves the digits of zero empty
            ("" | "0", _) => "0".to_string(),
            (digits, true) => format!("-{digits}"),
            (digits, false) => digits.to_string(),
        }),
    })
}

/// Values of a type for which `a {operator} b` gives `b`, or `None` if they are not all known.
fn replaced_values(
    checker: &Checker,
    ty: P<Type>,
    operator: LogicalOperator,
) -> Option<Vec<Value>> {
    let mut values: Vec<Value> = vec![];
    for part in union_constituents(&ty) {
        let is_possible = match operator {
            LogicalOperator::And => is_possibly_truthy(checker, *part),
            LogicalOperator::Coalesce => is_possibly_nullish(*part),
            LogicalOperator::Or => is_possibly_falsy(checker, *part),
        };
        if !is_possible {
            continue;
        }
        // Each of these two types has one falsy value
        let value = match part.flags() {
            TypeFlags::String if operator == LogicalOperator::Or => Value::String(String::new()),
            TypeFlags::BigInt if operator == LogicalOperator::Or => Value::BigInt("0".to_string()),
            _ => to_static_value(checker, *part)?,
        };
        // An expression of type `0` can still be `NaN`, for example in `(count && 1)`
        if value.is_strictly_equal(&Value::Number(0.0)) {
            return None;
        }
        if !values.iter().any(|it| it.is_strictly_equal(&value)) {
            values.push(value);
        }
    }
    Some(values)
}

/// `{}`, or an object type without members. TypeScript lets `0`, `''` and `false` in there.
fn is_empty_object_type(checker: &mut Checker, ty: P<Type>) -> bool {
    is_type_flag_set(ty, TypeFlags::Object)
        && checker.get_properties_of_type(ty).is_empty()
        && call_signatures(checker, ty).is_empty()
        && construct_signatures(checker, ty).is_empty()
        && checker.get_index_infos_of_type_exported(ty).is_empty()
}

/// Whether a value can be falsy although the type does not show it.
fn can_hide_falsy_value(checker: &mut Checker, ty: P<Type>) -> bool {
    union_constituents(&ty).iter().any(|part| {
        let parts = intersection_constituents(part);
        parts.len() > 1 && is_possibly_falsy(checker, *part)
            || parts.iter().all(|part| is_empty_object_type(checker, *part))
            || parts
                .iter()
                .any(|part| is_type_flag_set(*part, TypeFlags::Instantiable | TypeFlags::Enum))
    })
}

/// Whether `a` in `a {inner} b` can be a value for which `(a {inner} b) {operator} c` gives `c`.
fn can_use_left_hand_side(inner: LogicalOperator, operator: LogicalOperator) -> bool {
    match inner {
        LogicalOperator::And => operator != LogicalOperator::And,
        LogicalOperator::Coalesce => operator != LogicalOperator::Coalesce,
        LogicalOperator::Or => operator == LogicalOperator::And,
    }
}

fn logical_operator(operator: AssignmentOperator) -> Option<LogicalOperator> {
    match operator {
        AssignmentOperator::LogicalAnd => Some(LogicalOperator::And),
        AssignmentOperator::LogicalOr => Some(LogicalOperator::Or),
        AssignmentOperator::LogicalNullish => Some(LogicalOperator::Coalesce),
        _ => None,
    }
}

type IsSource<'s, 'a> = &'s dyn Fn(AstKind<'a>) -> bool;

/// Whether `is_source` holds for an expression that `node` can get a value from, if `node` is on
/// the left of the operator and that value makes it use the right side.
fn can_come_from<'a>(
    node: AstKind<'a>,
    operator: LogicalOperator,
    is_source: IsSource<'_, 'a>,
) -> bool {
    if is_source(node) {
        return true;
    }
    let comes_from = |node: AstKind<'a>| can_come_from(node, operator, is_source);
    let comes_from_expression = |it: &'a Expression<'a>| comes_from(without_parentheses(it));
    if let Some(expression) = asserted_expression(node) {
        return comes_from(expression);
    }
    match node {
        AstKind::ChainExpression(it) => comes_from(chain_element(it)),
        AstKind::AssignmentExpression(it) => {
            comes_from_expression(&it.right)
                || logical_operator(it.operator)
                    .is_some_and(|inner| can_use_left_hand_side(inner, operator))
                    && comes_from(assignment_target_node(&it.left))
        }
        AstKind::LogicalExpression(it) => {
            comes_from_expression(&it.right)
                || can_use_left_hand_side(it.operator, operator) && comes_from_expression(&it.left)
        }
        AstKind::AwaitExpression(it) => comes_from_expression(&it.argument),
        AstKind::ConditionalExpression(it) => {
            comes_from_expression(&it.consequent) || comes_from_expression(&it.alternate)
        }
        AstKind::SequenceExpression(it) => it.expressions.last().is_some_and(comes_from_expression),
        _ => optional_chain_can_come_from(node, is_source),
    }
}

/// An `undefined` from `a[i]` goes through the `?.` in `a[i]?.b`. In `a[i].b` it would throw.
fn optional_chain_can_come_from<'a>(node: AstKind<'a>, is_source: IsSource<'_, 'a>) -> bool {
    let Some(mut inner) = inner_link(node) else { return false };
    if is_optional(node) {
        return can_come_from(inner, LogicalOperator::Coalesce, is_source);
    }
    while let AstKind::TSNonNullExpression(it) = inner {
        inner = without_parentheses(&it.expression);
    }
    optional_chain_can_come_from(inner, is_source)
}

/// `left {operator} right`, or `None` for an operator that does not compare.
fn compare(left: &Value, operator: BinaryOperator, right: &Value) -> Option<bool> {
    if !(operator.is_equality() || operator.is_compare()) {
        return None;
    }
    if !matches!((left, right), (Value::BigInt(_), _) | (_, Value::BigInt(_))) {
        return match eslint_react_dom_static_value::binary(operator, left, right)? {
            Value::Boolean(value) => Some(value),
            _ => None,
        };
    }
    let is_nullish = |value: &Value| matches!(value, Value::Null | Value::Undefined);
    let order = compare_big_ints(left, right);
    Some(match operator {
        BinaryOperator::StrictEquality => left.is_strictly_equal(right),
        BinaryOperator::StrictInequality => !left.is_strictly_equal(right),
        BinaryOperator::Equality | BinaryOperator::Inequality => {
            let is_equal =
                !is_nullish(left) && !is_nullish(right) && order == Some(Ordering::Equal);
            is_equal == (operator == BinaryOperator::Equality)
        }
        BinaryOperator::LessThan => order.is_some_and(Ordering::is_lt),
        BinaryOperator::LessEqualThan => order.is_some_and(Ordering::is_le),
        BinaryOperator::GreaterThan => order.is_some_and(Ordering::is_gt),
        _ => order.is_some_and(Ordering::is_ge),
    })
}

/// Orders two values of which at least one is a `BigInt`. `None` means that all comparisons fail.
fn compare_big_ints(left: &Value, right: &Value) -> Option<Ordering> {
    fn to_big_int(value: &Value) -> Option<BigInt> {
        match value {
            Value::BigInt(digits) => digits.parse().ok(),
            Value::String(text) if text.trim().is_empty() => Some(BigInt::ZERO),
            Value::String(text) => text.trim().parse().ok(),
            Value::Boolean(value) => Some(BigInt::from(u8::from(*value))),
            Value::Null => Some(BigInt::ZERO),
            _ => None,
        }
    }
    fn compare_with_number(big_int: &Value, number: f64) -> Option<Ordering> {
        if number.is_nan() {
            return None;
        }
        if number.is_infinite() {
            return Some(if number > 0.0 { Ordering::Less } else { Ordering::Greater });
        }
        // The whole part has a finite number of digits, and the rest decides if they are equal
        let whole: BigInt = format!("{:.0}", number.trunc()).parse().ok()?;
        let rest = number.fract().partial_cmp(&0.0)?.reverse();
        Some(to_big_int(big_int)?.cmp(&whole).then(rest))
    }
    match (left, right) {
        (_, Value::Number(number)) => compare_with_number(left, *number),
        (Value::Number(number), _) => compare_with_number(right, *number).map(Ordering::reverse),
        _ => Some(to_big_int(left)?.cmp(&to_big_int(right)?)),
    }
}

fn is_discriminant_type(ty: P<Type>) -> bool {
    let flags = TypeFlags::Unit | TypeFlags::TemplateLiteral;
    union_constituents(&ty).iter().all(|part| is_type_flag_set(*part, flags))
}

/// Whether no value can have both types. Neither is a union or an intersection.
fn are_atomic_types_disjoint(checker: &mut Checker, a: P<Type>, b: P<Type>) -> bool {
    let constrained_a = checker.get_base_constraint_of_type(a).unwrap_or(a);
    let constrained_b = checker.get_base_constraint_of_type(b).unwrap_or(b);
    if constrained_a != a || constrained_b != b {
        return are_types_disjoint(checker, constrained_a, constrained_b);
    }
    if checker.is_type_assignable_to_exported(a, b) || checker.is_type_assignable_to_exported(b, a)
    {
        return false;
    }
    let is_object = |ty| is_type_flag_set(ty, TypeFlags::Object);
    if is_nullish_type(a) && is_object(b) || is_nullish_type(b) && is_object(a) {
        return true;
    }
    let is_template = |ty| is_type_flag_set(ty, TypeFlags::TemplateLiteral);
    if is_template(a) && is_template(b) {
        return false;
    }
    let domains = TypeFlags::BigIntLike
        | TypeFlags::BooleanLike
        | TypeFlags::ESSymbolLike
        | TypeFlags::EnumLike
        | TypeFlags::NonPrimitive
        | TypeFlags::Null
        | TypeFlags::NumberLike
        | TypeFlags::StringLike
        | TypeFlags::Undefined
        | TypeFlags::Void;
    if is_type_flag_set(a, domains) && is_type_flag_set(b, domains) {
        return true;
    }
    if !is_object(a) || !is_object(b) {
        return false;
    }
    // Two object types exclude each other if a property like `kind` does
    let properties = checker.get_properties_of_type(a);
    properties.iter().any(|property| {
        let Some(other) = get_property_of_type(checker, b, property.name()) else { return false };
        let is_optional = |symbol| is_symbol_flag_set(symbol, ast::SymbolFlags::Optional);
        if is_optional(*property) && is_optional(other) {
            return false;
        }
        let a = checker.get_type_of_symbol_exported(*property);
        let b = checker.get_type_of_symbol_exported(other);
        (is_discriminant_type(a) || is_discriminant_type(b)) && are_types_disjoint(checker, a, b)
    })
}

fn are_types_disjoint(checker: &mut Checker, argument: P<Type>, predicate: P<Type>) -> bool {
    union_constituents(&argument).iter().all(|argument| {
        union_constituents(&predicate).iter().all(|predicate| {
            intersection_constituents(argument).iter().any(|argument| {
                intersection_constituents(predicate)
                    .iter()
                    .any(|predicate| are_atomic_types_disjoint(checker, *argument, *predicate))
            })
        })
    })
}

/// What the checks of one file share.
struct Conditions<'c, 'a> {
    ctx: &'c LintContext<'a>,
    is_strict: bool,
    /// Whether the type of `a[i]` includes `undefined`.
    is_index_checked: bool,
    /// `a && b` expressions whose right side a condition around them has checked. A condition comes
    /// before its parts, so it is here before its own turn.
    checked: FxHashSet<NodeId>,
}

impl<'a> Conditions<'_, 'a> {
    fn report(&self, span: Span, message: impl Into<std::borrow::Cow<'static, str>>) {
        self.ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
    }

    fn type_at(&self, node: AstKind<'a>) -> P<Type> {
        constrained_type_at(self.ctx.types(), node)
    }

    /// `array[i]`, whose type leaves out that the index can be too high.
    fn is_array_index(&self, node: AstKind<'a>) -> bool {
        let AstKind::ComputedMemberExpression(member) = node else { return false };
        let ty = self.type_at(without_parentheses(&member.object));
        let parts = union_constituents(&ty);
        let checker = self.ctx.types().checker();
        parts.iter().any(|part| checker.is_array_type(*part))
            // TypeScript knows what a literal index into a tuple gives
            || !unparenthesized(&member.expression).is_literal()
                && parts.iter().any(|part| part.is_tuple_type())
    }

    fn is_nullable_member(&self, node: AstKind<'a>) -> bool {
        let types = self.ctx.types();
        let Some(object) = inner_link(node) else { return false };
        let object = types.type_at(object);
        let name = match node {
            AstKind::ComputedMemberExpression(it) => {
                let property = types.type_at(without_parentheses(&it.expression));
                return is_nullable_property_type(&mut types.checker(), object, property);
            }
            AstKind::StaticMemberExpression(it) => it.property.name.to_string(),
            AstKind::PrivateFieldExpression(it) => format!("#{}", it.field.name),
            _ => return false,
        };
        types
            .checker()
            .get_properties_of_type(object)
            .iter()
            .find(|property| ast::symbol_name(**property) == name)
            .is_some_and(|property| is_symbol_flag_set(*property, ast::SymbolFlags::Optional))
    }

    /// Whether `a[b]` can hold something else than `null` or `undefined`.
    fn has_non_nullish_computed_member(&self, node: AstKind<'a>) -> bool {
        let AstKind::ComputedMemberExpression(member) = node else { return false };
        let object = self.type_at(without_parentheses(&member.object));
        let property = self.type_at(without_parentheses(&member.expression));
        let Some(names) = get_literal_property_names(property) else { return false };
        let mut checker = self.ctx.types().checker();
        let types: Option<Vec<P<Type>>> = names
            .iter()
            .map(|name| checker.get_type_of_property_of_type_exported(object, name))
            .collect();
        types.is_some_and(|types| types.into_iter().any(is_possibly_non_nullish))
    }

    fn check(&mut self, node: AstKind<'a>) {
        self.check_condition(node, false, node.span());
    }

    /// Reports a condition that is always true or always false.
    ///
    /// @param `is_negated` - Whether an odd number of `!` stood in front.
    /// @param `span` - Place of the whole condition with its `!`.
    fn check_condition(&mut self, node: AstKind<'a>, is_negated: bool, span: Span) {
        if let AstKind::UnaryExpression(it) = node
            && it.operator == UnaryOperator::LogicalNot
        {
            return self.check_condition(without_parentheses(&it.argument), !is_negated, span);
        }
        if !self.is_index_checked && self.is_array_index(node) {
            return;
        }
        if let AstKind::LogicalExpression(it) = node
            && it.operator != LogicalOperator::Coalesce
        {
            // The left side gets its own turn. The right side only decides something in here
            if is_only_used_for_truthiness(it.node_id.get(), self.ctx) {
                self.checked.insert(it.node_id.get());
                self.check(without_parentheses(&it.right));
            }
            return;
        }
        let ty = self.type_at(node);
        if is_always_necessary(ty) {
            return;
        }
        let (is_truthy, is_falsy) = {
            let checker = self.ctx.types().checker();
            (is_possibly_truthy(&checker, ty), is_possibly_falsy(&checker, ty))
        };
        let result =
            if union_constituents(&ty).iter().any(|part| is_type_flag_set(*part, TypeFlags::Never))
            {
                return self.report(span, "Unnecessary conditional, value is `never`.");
            } else if !is_truthy {
                is_negated
            } else if !is_falsy {
                !is_negated
            } else {
                return;
            };
        let result = if result { "truthy" } else { "falsy" };
        self.report(span, format!("Unnecessary conditional, value is always {result}."));
    }

    /// Reports a left side of `??` that is never or always `null` or `undefined`.
    fn check_nullish(&self, node: AstKind<'a>) {
        let ty = self.type_at(node);
        let has_flag = |flags: TypeFlags| {
            union_constituents(&ty).iter().any(|part| is_type_flag_set(*part, flags))
        };
        if has_flag(
            TypeFlags::Any
                | TypeFlags::Unknown
                | TypeFlags::TypeParameter
                | TypeFlags::TypeVariable
                | TypeFlags::Conditional,
        ) {
            return;
        }
        if has_flag(TypeFlags::Never) {
            self.report(node.span(), "Unnecessary conditional, value is `never`.");
        } else if !is_possibly_nullish(ty) && !self.is_nullable_member(node) {
            let hides_undefined = !self.is_index_checked
                && (self.is_array_index(node)
                    || matches!(node, AstKind::ChainExpression(it)
                        if !matches!(it.expression, ChainElement::TSNonNullExpression(_))
                            && self.has_optional_array_index(chain_element(it))));
            if !hides_undefined {
                self.report(node.span(), "Unnecessary conditional, expected left-hand side of `??` operator to be possibly null or undefined.");
            }
        } else if union_constituents(&ty).iter().all(|part| is_nullish_type(*part))
            && !self.has_non_nullish_computed_member(node)
        {
            self.report(node.span(), "Unnecessary conditional, left-hand side of `??` operator is always `null` or `undefined`.");
        }
    }

    /// Reports a comparison of two values that the types already know, or that cannot be equal.
    fn check_comparison(
        &self,
        span: Span,
        left: AstKind<'a>,
        right: AstKind<'a>,
        operator: BinaryOperator,
    ) {
        if !(operator.is_equality() || operator.is_compare()) {
            return;
        }
        let (left, right) = (self.type_at(left), self.type_at(right));
        {
            let mut checker = self.ctx.types().checker();
            let values = (to_static_value(&checker, left), to_static_value(&checker, right));
            if let (Some(left_value), Some(right_value)) = values {
                let result = compare(&left_value, operator, &right_value).unwrap_or_default();
                let left = checker.type_text(left);
                let right = checker.type_text(right);
                let operator = operator.as_str();
                return self.report(span, format!("Unnecessary conditional, comparison is always {result}, since `{left} {operator} {right}` is {result}."));
            }
        }
        // TypeScript itself does not report these: https://github.com/microsoft/TypeScript/issues/37160
        if !self.is_strict {
            return;
        }
        let is_comparable = |ty: P<Type>, flags: TypeFlags| {
            let mut flags = flags
                | TypeFlags::Any
                | TypeFlags::Unknown
                | TypeFlags::TypeParameter
                | TypeFlags::TypeVariable
                | TypeFlags::Conditional;
            if matches!(operator, BinaryOperator::Equality | BinaryOperator::Inequality) {
                flags |= TypeFlags::Null | TypeFlags::Undefined | TypeFlags::Void;
            }
            union_constituents(&ty).iter().any(|part| is_type_flag_set(*part, flags))
        };
        let has_no_overlap = |a: P<Type>, b: P<Type>| {
            a.flags() == TypeFlags::Undefined
                && !is_comparable(b, TypeFlags::Undefined | TypeFlags::Void)
                || a.flags() == TypeFlags::Null && !is_comparable(b, TypeFlags::Null)
        };
        if has_no_overlap(left, right) || has_no_overlap(right, left) {
            self.report(span, "Unnecessary conditional, the types have no overlap.");
        }
    }

    /// The value of `null`, `undefined`, `void 0` and other plain values.
    fn static_value_of(&self, expression: &'a Expression<'a>) -> Option<Value> {
        let expression = unparenthesized(expression);
        let is_plain = expression.is_literal()
            || match expression {
                Expression::TemplateLiteral(_) => true,
                Expression::Identifier(it) => it.name == "undefined",
                Expression::UnaryExpression(it) => {
                    it.operator == UnaryOperator::Void && unparenthesized(&it.argument).is_literal()
                }
                _ => false,
            };
        is_plain.then(|| static_node_value(AstKind::from_expression(expression), self.ctx))?
    }

    /// Whether a member is read through an index signature, for example of a `Record`.
    fn is_index_signature_access(&self, node: AstKind<'a>) -> bool {
        let names = match node {
            AstKind::ComputedMemberExpression(it) => {
                get_literal_property_names(self.type_at(without_parentheses(&it.expression)))
            }
            AstKind::StaticMemberExpression(it) => Some(vec![it.property.name.to_string()]),
            _ => return false,
        };
        let Some(object) = inner_link(node) else { return false };
        let ty = self.type_at(object);
        let mut checker = self.ctx.types().checker();
        union_constituents(&ty).iter().any(|part| {
            !checker.get_index_infos_of_type_exported(*part).is_empty()
                && names.as_ref().is_none_or(|names| {
                    names.iter().any(|name| checker.get_property_of_type(*part, name).is_none())
                })
        })
    }

    /// Whether a value comes from `a && b` with a falsy `a` that the type does not show.
    fn has_hidden_falsy_operand(&self, node: AstKind<'a>, operator: LogicalOperator) -> bool {
        can_come_from(node, operator, &|source| {
            let left = match source {
                AstKind::LogicalExpression(it) if it.operator == LogicalOperator::And => {
                    without_parentheses(&it.left)
                }
                AstKind::AssignmentExpression(it)
                    if it.operator == AssignmentOperator::LogicalAnd =>
                {
                    assignment_target_node(&it.left)
                }
                _ => return false,
            };
            let ty = self.ctx.types().type_at(left);
            can_hide_falsy_value(&mut self.ctx.types().checker(), ty)
        })
    }

    /// Whether a chain such as `(a as B).b.c()` starts with an `any` that got a type by assertion.
    fn is_read_from_asserted_any(&self, node: AstKind<'a>) -> bool {
        let mut object = node;
        loop {
            object = match object {
                AstKind::ChainExpression(it) => chain_element(it),
                AstKind::TSNonNullExpression(it) => without_parentheses(&it.expression),
                AstKind::TSAsExpression(_) | AstKind::TSTypeAssertion(_) => {
                    let Some(expression) = asserted_expression(object) else { return false };
                    if is_always_necessary(self.type_at(expression)) {
                        return true;
                    }
                    expression
                }
                _ => match inner_link(object) {
                    Some(inner) => inner,
                    None => return false,
                },
            };
        }
    }

    /// Whether a value comes from `a as B` or `a!`, where `a` can be another value that the
    /// operator would replace.
    fn has_other_value_before_assertion(
        &self,
        node: AstKind<'a>,
        operator: LogicalOperator,
        value: &Value,
        is_awaited: bool,
    ) -> bool {
        can_come_from(node, operator, &|source| match source {
            AstKind::AwaitExpression(it) => {
                let argument = without_parentheses(&it.argument);
                self.has_other_value_before_assertion(argument, operator, value, true)
            }
            AstKind::TSAsExpression(_)
            | AstKind::TSNonNullExpression(_)
            | AstKind::TSTypeAssertion(_) => {
                let Some(expression) = asserted_expression(source) else { return false };
                let mut ty = self.type_at(expression);
                let mut checker = self.ctx.types().checker();
                if is_awaited {
                    ty = checker.get_awaited_type(ty).unwrap_or(ty);
                }
                is_always_necessary(ty)
                    || operator == LogicalOperator::Or && can_hide_falsy_value(&mut checker, ty)
                    || replaced_values(&checker, ty, operator).is_none_or(|values| {
                        values.iter().any(|other| !other.is_strictly_equal(value))
                    })
            }
            _ if inner_link(source).is_some() => self.is_read_from_asserted_any(source),
            _ => false,
        })
    }

    /// Reports `a ?? b`, `a || b` and `a && b` where `b` is what `a` already is whenever `b` counts.
    fn check_right_hand_side(
        &self,
        node: AstKind<'a>,
        left: AstKind<'a>,
        right: &'a Expression<'a>,
        operator: LogicalOperator,
    ) {
        if !self.is_strict {
            return;
        }
        let Some(right_value) = self.static_value_of(right) else { return };
        let ty = self.type_at(left);
        let is_assignment = matches!(node, AstKind::AssignmentExpression(_));
        let mut target = left;
        while let Some(expression) = asserted_expression(target) {
            target = expression;
        }
        if is_always_necessary(ty)
            // The type of a place to write to leaves out that it can be missing
            || is_assignment && (self.is_nullable_member(target) || self.is_index_signature_access(target))
        {
            return;
        }
        let types = self.ctx.types();
        if operator != LogicalOperator::And
            && (self.has_hidden_falsy_operand(left, operator)
                || operator == LogicalOperator::Or
                    && can_hide_falsy_value(&mut types.checker(), ty))
        {
            return;
        }
        let values = {
            let checker = types.checker();
            // The left side has its own report then
            if operator != LogicalOperator::Coalesce
                && (!is_possibly_truthy(&checker, ty) || !is_possibly_falsy(&checker, ty))
            {
                return;
            }
            replaced_values(&checker, ty, operator)
        };
        let Some(mut values) = values else { return };
        let has_index_signature_read = || {
            can_come_from(left, LogicalOperator::Coalesce, &|source| {
                self.is_index_signature_access(source)
            })
        };
        if operator != LogicalOperator::And
            && !values.is_empty()
            && !values.iter().any(|value| matches!(value, Value::Undefined))
            && has_index_signature_read()
        {
            values.push(Value::Undefined);
        }
        if values.len() != 1
            || !values[0].is_strictly_equal(&right_value)
            || !is_possibly_non_nullish(ty)
            || self.has_other_value_before_assertion(left, operator, &right_value, false)
        {
            return;
        }

        let source = self.ctx.source_code();
        let name = if is_assignment {
            format!("{}=", operator.as_str())
        } else {
            operator.as_str().to_string()
        };
        let right = source.text_of(unparenthesized(right).span());
        let diagnostic = OxcDiagnostic::warn(format!("Unnecessary `{name} {right}`, the left-hand side is already `{right}` whenever the right-hand side would be used."))
            .with_label(node.span());
        if is_assignment {
            return self.ctx.diagnostic(diagnostic);
        }
        let token = source
            .tokens_in(Span::new(left.span().end, node.span().end))
            .iter()
            .find(|token| source.value(token) == name);
        let (Some(token), Some(last)) = (token, source.last_token(node.span())) else { return };
        let Some(before) = source.token_before(token.start()) else { return };
        if source.comments_exist_between(token.end(), last.start()) {
            return self.ctx.diagnostic(diagnostic);
        }
        // A comment in front of the operator stays, because it can end the line
        let start = if source.comments_exist_between(before.end(), token.start()) {
            token.start()
        } else {
            before.end()
        };
        let fixer = RuleFixer::new(crate::fixer::FixKind::Suggestion, self.ctx);
        let fix = fixer
            .delete_range(Span::new(start, node.span().end))
            .with_message(format!("Remove the `{name}` operator and its right-hand side"));
        self.ctx.diagnostic_with_suggestions(diagnostic, [fix]);
    }

    /// Checks the argument of a function such as `isString(x)` or `assert(x)`.
    fn check_type_predicate(&mut self, call: &'a CallExpression<'a>) {
        if let Some(argument) = find_truthiness_asserted_argument(call, self.ctx) {
            self.check(without_parentheses(argument));
        }
        let Some(guard) = find_type_guard_asserted_argument(call, self.ctx) else { return };
        let argument = without_parentheses(guard.argument);
        let ty = self.type_at(argument);
        let result = {
            let mut checker = self.ctx.types().checker();
            if !is_type_flag_set(ty, TypeFlags::Any | TypeFlags::Unknown)
                && checker.is_type_assignable_to_exported(ty, guard.ty)
                && (checker.is_type_assignable_to_exported(guard.ty, ty) || guard.ty.is_union())
            {
                "already has"
            } else if are_types_disjoint(&mut checker, ty, guard.ty) {
                "can never have"
            } else {
                return;
            }
        };
        let function = if guard.asserts { "assertion function" } else { "type guard" };
        self.report(argument.span(), format!("Unnecessary conditional, expression {result} the type being checked by the {function}."));
    }

    /// Checks what the callback of an array method such as `filter` returns.
    fn check_array_predicate(&mut self, call: &'a CallExpression<'a>) {
        let Some(callback) = call.arguments.first() else { return };
        if !is_array_method_call_with_predicate(call, self.ctx) {
            return;
        }
        let callback = match callback {
            Argument::SpreadElement(it) => AstKind::SpreadElement(it),
            callback => without_parentheses(callback.to_expression()),
        };
        let returned = match FunctionNode::of(callback) {
            Some(FunctionNode::Arrow(it)) => match it.body.as_expression() {
                Some(body) => Some(body),
                None => it.body.as_function_body().and_then(only_returned_value),
            },
            Some(FunctionNode::Function(it)) => it.body.as_deref().and_then(only_returned_value),
            None => None,
        };
        if let Some(returned) = returned {
            return self.check(without_parentheses(returned));
        }

        let ty = self.type_at(callback);
        let (mut has_falsy, mut has_truthy) = (false, false);
        {
            let mut checker = self.ctx.types().checker();
            let signatures = get_call_signatures_of_type(&mut checker, ty);
            if signatures.is_empty() {
                return;
            }
            for signature in signatures {
                let mut ty = checker.get_return_type_of_signature(signature);
                if is_type_parameter(ty) {
                    let Some(constraint) = checker.get_base_constraint_of_type(ty) else { return };
                    ty = constraint;
                }
                if is_type_any_type(ty) || is_type_unknown_type(ty) {
                    return;
                }
                has_falsy |= is_possibly_falsy(&checker, ty);
                has_truthy |= is_possibly_truthy(&checker, ty);
                if has_falsy && has_truthy {
                    return;
                }
            }
        }
        let result = if has_falsy { "falsy" } else { "truthy" };
        self.report(
            callback.span(),
            format!("This callback should return a conditional, but return is always {result}."),
        );
    }

    /// Whether a chain holds `array[i]?.`. All types after it leave out that it can be `undefined`.
    fn has_optional_array_index(&self, node: AstKind<'a>) -> bool {
        let Some(inner) = inner_link(node) else { return false };
        is_optional(node) && self.is_array_index(inner) || self.has_optional_array_index(inner)
    }

    /// Whether a member can be `null` or `undefined` only because its object can be.
    fn is_nullable_from_object(&self, node: AstKind<'a>) -> bool {
        let Some(object) = inner_link(node) else { return false };
        let previous = self.type_at(object);
        if !previous.is_union() {
            return false;
        }
        let types = self.ctx.types();
        let (name, computed) = match node {
            AstKind::StaticMemberExpression(it) => (it.property.name.as_str(), None),
            AstKind::ComputedMemberExpression(it) => match unparenthesized(&it.expression) {
                Expression::Identifier(name) => {
                    let ty = self.type_at(AstKind::IdentifierReference(name));
                    (name.name.as_str(), Some(ty))
                }
                _ => return false,
            },
            AstKind::CallExpression(_) => ("", None),
            _ => return false,
        };
        let mut checker = types.checker();
        let checker = &mut *checker;
        let is_own_nullable = previous.types().iter().any(|part| {
            if matches!(node, AstKind::CallExpression(_)) {
                return call_signatures(checker, *part).iter().any(|signature| {
                    is_nullable_type(checker.get_return_type_of_signature(*signature))
                });
            }
            if let Some(property) = computed {
                return is_nullable_property_type(checker, *part, property);
            }
            if let Some(ty) = checker.get_type_of_property_of_type_exported(*part, name) {
                return is_nullable_type(ty);
            }
            checker.get_index_infos_of_type_exported(*part).iter().any(|info| {
                get_type_name(checker, info.key_type()) == "string"
                    && (self.is_index_checked || is_nullable_type(info.value_type()))
            })
        });
        !is_own_nullable && is_nullable_type(previous)
    }

    /// Reports a `?.` after a value that is never `null` or `undefined`.
    ///
    /// @param `replacement` - What has to stand there instead of `?.`.
    fn check_optional_chain(&self, node: AstKind<'a>, replacement: &'static str) {
        if !is_optional(node) || !self.is_index_checked && self.has_optional_array_index(node) {
            return;
        }
        let Some(inner) = inner_link(node) else { return };
        let ty = self.type_at(inner);
        if is_always_necessary(ty) || is_nullable_type(ty) && !self.is_nullable_from_object(inner) {
            return;
        }
        let source = self.ctx.source_code();
        let Some(token) = source
            .tokens_in(Span::new(inner.span().end, node.span().end))
            .iter()
            .find(|token| source.value(token) == "?.")
        else {
            return;
        };
        let fixer = RuleFixer::new(crate::fixer::FixKind::Suggestion, self.ctx);
        self.ctx.diagnostic_with_suggestions(
            OxcDiagnostic::warn("Unnecessary optional chain on a non-nullish value.")
                .with_label(token.span()),
            [fixer
                .replace(token.span(), replacement)
                .with_message("Remove unnecessary optional chain")],
        );
    }
}

/// The value of a function that does nothing but return it.
fn only_returned_value<'a>(body: &'a FunctionBody<'a>) -> Option<&'a Expression<'a>> {
    match body.statements.as_slice() {
        [Statement::ReturnStatement(it)] if body.directives.is_empty() => it.argument.as_ref(),
        _ => None,
    }
}

fn is_nullable_property_type(checker: &mut Checker, object: P<Type>, property: P<Type>) -> bool {
    if property.is_union() {
        return property
            .types()
            .iter()
            .any(|part| is_nullable_property_type(checker, object, *part));
    }
    if let Some(name) = literal_text(property)
        && let Some(ty) = checker.get_type_of_property_of_type_exported(object, &name)
    {
        return is_nullable_type(ty);
    }
    let name = get_type_name(checker, property);
    checker
        .get_index_infos_of_type_exported(object)
        .iter()
        .any(|info| get_type_name(checker, info.key_type()) == name)
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnnecessaryCondition>();
}
