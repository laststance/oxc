use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use oxc_ast::{AstKind, ast::*};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_type_aware::{
    checker::{Type, TypeFlags},
    core::P,
};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ts_api_utils::{
            intersection_constituents, is_type_flag_set, type_constituents, union_constituents,
        },
        type_utils::is_nullable_type,
        typescript::{
            OperatorPrecedence, assignment_target_node, estree_parent_node,
            get_operator_precedence_for_node, is_conditional_test, is_strict_null_checks,
            passes_value_to_parent, report_no_strict_null_checks, unparenthesized,
        },
    },
    fixer::RuleFixer,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct PreferNullishCoalescing(Box<Config>);

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
#[expect(clippy::struct_excessive_bools, reason = "these are the options of the original")]
pub struct Config {
    /// Whether to run without `strictNullChecks`. The types are then too vague for useful reports.
    pub allow_rule_to_run_without_strict_null_checks_i_know_what_i_am_doing: bool,
    /// Whether to skip arguments of `Boolean`.
    pub ignore_boolean_coercion: bool,
    /// Whether to skip conditions, such as in `if (a || b)`.
    pub ignore_conditional_tests: bool,
    /// Whether to skip `if (!a) a = b;`.
    pub ignore_if_statements: bool,
    /// Whether to skip `a || b` next to `&&`.
    pub ignore_mixed_logical_expressions: bool,
    /// Primitive types whose falsy values may count as missing. `true` stands for all of them.
    pub ignore_primitives: IgnorePrimitives,
    /// Whether to skip `a ? a : b`.
    pub ignore_ternary_tests: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            allow_rule_to_run_without_strict_null_checks_i_know_what_i_am_doing: false,
            ignore_boolean_coercion: false,
            ignore_conditional_tests: true,
            ignore_if_statements: false,
            ignore_mixed_logical_expressions: false,
            ignore_primitives: IgnorePrimitives::Some(PrimitiveTypes::default()),
            ignore_ternary_tests: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum IgnorePrimitives {
    All(bool),
    Some(PrimitiveTypes),
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[expect(clippy::struct_excessive_bools, reason = "these are the options of the original")]
pub struct PrimitiveTypes {
    pub bigint: bool,
    pub boolean: bool,
    pub number: bool,
    pub string: bool,
}

impl IgnorePrimitives {
    fn flags(&self) -> TypeFlags {
        let all = [
            TypeFlags::BigIntLike,
            TypeFlags::BooleanLike,
            TypeFlags::NumberLike,
            TypeFlags::StringLike,
        ];
        let is_ignored = match self {
            Self::All(is_ignored) => [*is_ignored; 4],
            Self::Some(it) => [it.bigint, it.boolean, it.number, it.string],
        };
        let mut flags = TypeFlags::None;
        for (flag, is_ignored) in all.into_iter().zip(is_ignored) {
            if is_ignored {
                flags |= flag;
            }
        }
        flags
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Asks for `??` and `??=` in place of `||`, `||=`, a ternary or an `if` that only guard against
    /// a missing value.
    ///
    /// ### Why is this bad?
    ///
    /// `||` also replaces `0`, `''` and `false`, although they are values that someone set. `??`
    /// only replaces `null` and `undefined`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// declare const a: string | null;
    /// declare const b: string;
    ///
    /// const c = a || b;
    /// const d = a !== null ? a : b;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// declare const a: string | null;
    /// declare const b: string;
    ///
    /// const c = a ?? b;
    /// ```
    PreferNullishCoalescing,
    typescript,
    pedantic,
    suggestion,
    tokens,
    types,
    config = Config,
    version = "1.100.0",
    short_description =
        "Enforce using the nullish coalescing operator instead of logical assignments or chaining.",
);

/// How a condition asks whether a value is missing.
#[derive(Clone, Copy, PartialEq, Eq)]
enum NullishCheck {
    /// `a`
    Truthy,
    /// `!a`
    Falsy,
    Compare(BinaryOperator),
}

impl NullishCheck {
    /// Whether the check holds for a value that is there.
    fn is_positive(self) -> bool {
        matches!(
            self,
            Self::Truthy
                | Self::Compare(BinaryOperator::Inequality | BinaryOperator::StrictInequality)
        )
    }
}

impl Rule for PreferNullishCoalescing {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn to_configuration(&self) -> Option<Result<serde_json::Value, serde_json::Error>> {
        Some(serde_json::to_value(&*self.0))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::Program(_) => {
                if !self.0.allow_rule_to_run_without_strict_null_checks_i_know_what_i_am_doing
                    && !is_strict_null_checks(ctx.types())
                {
                    report_no_strict_null_checks(ctx);
                }
            }
            AstKind::AssignmentExpression(it) if it.operator == AssignmentOperator::LogicalOr => {
                self.check_or(node, assignment_target_node(&it.left), &it.right, true, ctx);
            }
            AstKind::LogicalExpression(it) if it.operator == LogicalOperator::Or => {
                self.check_or(node, without_parentheses(&it.left), &it.right, false, ctx);
            }
            AstKind::ConditionalExpression(it) if !self.0.ignore_ternary_tests => {
                self.check_ternary(node, it, ctx);
            }
            AstKind::IfStatement(it) if !self.0.ignore_if_statements && it.alternate.is_none() => {
                self.check_if(node, it, ctx);
            }
            _ => {}
        }
    }
}

impl PreferNullishCoalescing {
    fn is_type_eligible(&self, ty: P<Type>) -> bool {
        if !is_nullable_type(ty) {
            return false;
        }
        let ignored = self.0.ignore_primitives.flags();
        if ignored == TypeFlags::None {
            return true;
        }
        // `any` and `unknown` can hold one of the primitives
        !is_type_flag_set(ty, TypeFlags::Any | TypeFlags::Unknown)
            && !type_constituents(&ty)
                .iter()
                .flat_map(intersection_constituents)
                .any(|part| is_type_flag_set(*part, ignored))
    }

    /// Whether a check for truthiness can turn into a check for `null` and `undefined`.
    fn is_truthiness_check_eligible<'a>(
        &self,
        node: &AstNode<'a>,
        tested: AstKind<'a>,
        ctx: &LintContext<'a>,
    ) -> bool {
        if self.0.ignore_conditional_tests && is_conditional_test(node.id(), ctx) {
            return false;
        }
        if self.0.ignore_boolean_coercion && is_boolean_constructor_context(node.id(), ctx) {
            // `Boolean(a ? a : b)` still counts
            let is_ternary_argument = matches!(node.kind(), AstKind::ConditionalExpression(_))
                && matches!(estree_parent_node(node.id(), ctx).kind(), AstKind::CallExpression(_));
            if !is_ternary_argument {
                return false;
            }
        }
        self.is_type_eligible(ctx.types().type_at(tested))
    }

    fn check_or<'a>(
        &self,
        node: &AstNode<'a>,
        left: AstKind<'a>,
        right: &'a Expression<'a>,
        is_assignment: bool,
        ctx: &LintContext<'a>,
    ) {
        if !self.is_truthiness_check_eligible(node, left, ctx)
            || self.0.ignore_mixed_logical_expressions
                && is_mixed_logical_expression(node, left, without_parentheses(right), ctx)
        {
            return;
        }
        let (operator, description, equals) =
            if is_assignment { ("||=", "assignment", "=") } else { ("||", "or", "") };
        let source = ctx.source_code();
        let Some(token) = source
            .tokens_in(Span::new(left.span().end, node.kind().span().end))
            .iter()
            .find(|token| source.value(token) == operator)
        else {
            return;
        };
        let fixer = RuleFixer::new(crate::fixer::FixKind::Suggestion, ctx).for_multifix();
        let mut fix = fixer.new_fix_with_capacity(3);
        // `a && b ?? c` is a syntax error without parentheses
        if is_logical_or(estree_parent_node(node.id(), ctx).kind()) {
            let start = match left {
                AstKind::LogicalExpression(it) if !is_logical_or(without_parentheses(&it.left)) => {
                    unparenthesized(&it.right).span()
                }
                _ => left.span(),
            };
            fix.push(fixer.insert_text_before_range(start, "("));
            fix.push(fixer.insert_text_after_range(unparenthesized(right).span(), ")"));
        }
        fix.push(fixer.replace(token.span(), format!("??{equals}")));
        let message = format!(
            "Prefer using nullish coalescing operator (`??{equals}`) instead of a logical {description} (`||{equals}`), as it is a safer operator."
        );
        ctx.diagnostic_with_suggestions(
            OxcDiagnostic::warn(message).with_label(token.span()),
            [fix.with_message(format!("Fix to nullish coalescing operator (`??{equals}`)."))],
        );
    }

    fn check_ternary<'a>(
        &self,
        node: &AstNode<'a>,
        ternary: &'a ConditionalExpression<'a>,
        ctx: &LintContext<'a>,
    ) {
        let test = without_parentheses(&ternary.test);
        let Some((check, compared)) = parse_test(test) else { return };
        let consequent = without_parentheses(&ternary.consequent);
        let alternate = without_parentheses(&ternary.alternate);
        let (present, missing) =
            if check.is_positive() { (consequent, alternate) } else { (alternate, consequent) };
        let Some(left) = self.find_left_node(node, test, present, &compared, check, ctx) else {
            return;
        };
        let mut right = text_with_parentheses(missing, ctx).to_string();
        if parentheses_of(missing, ctx).is_none()
            && get_operator_precedence_for_node(missing) <= OperatorPrecedence::Conditional
        {
            right = format!("({right})");
        }
        let fixer = RuleFixer::new(crate::fixer::FixKind::Suggestion, ctx);
        let code = format!("{} ?? {right}", text_with_parentheses(left, ctx));
        ctx.diagnostic_with_suggestions(
            OxcDiagnostic::warn("Prefer using nullish coalescing operator (`??`) instead of a ternary expression, as it is simpler to read.")
                .with_label(ternary.span),
            [fixer
                .replace(ternary.span, code)
                .with_message("Fix to nullish coalescing operator (`??`).")],
        );
    }

    fn check_if<'a>(
        &self,
        node: &AstNode<'a>,
        statement: &'a IfStatement<'a>,
        ctx: &LintContext<'a>,
    ) {
        let (body, is_block) = match &statement.consequent {
            Statement::BlockStatement(block) => match block.body.as_slice() {
                [Statement::ExpressionStatement(it)] => (it, true),
                _ => return,
            },
            Statement::ExpressionStatement(it) => (it, false),
            _ => return,
        };
        let Expression::AssignmentExpression(assignment) = unparenthesized(&body.expression) else {
            return;
        };
        let left = assignment_target_node(&assignment.left);
        let test = without_parentheses(&statement.test);
        if !is_member_access_like(left) {
            return;
        }
        let Some((check, compared)) = parse_test(test) else { return };
        if check.is_positive()
            || self.find_left_node(node, test, left, &compared, check, ctx).is_none()
        {
            return;
        }

        // Comments inside of the statement move next to it
        let source = ctx.source_code();
        let comments = |start: u32, end: u32| {
            source
                .comments_in(Span::new(start, end))
                .iter()
                .map(|comment| source.text_of(comment.span))
                .collect::<Vec<_>>()
        };
        let before = source
            .token_before(assignment.span.start)
            .map_or_else(Vec::new, |token| comments(token.end(), assignment.span.start));
        let mut code = String::new();
        for comment in before {
            code.push_str(comment);
            code.push(if is_block { '\n' } else { ' ' });
        }
        code.push_str(text_with_parentheses(left, ctx));
        code.push_str(" ??= ");
        code.push_str(text_with_parentheses(without_parentheses(&assignment.right), ctx));
        code.push(';');
        if is_block && let Some(token) = source.token_after(body.span.end) {
            let after = comments(body.span.end, token.start());
            if !after.is_empty() {
                code.push(' ');
                code.push_str(&after.join("\n"));
            }
        }
        let fixer = RuleFixer::new(crate::fixer::FixKind::Suggestion, ctx);
        ctx.diagnostic_with_suggestions(
            OxcDiagnostic::warn("Prefer using nullish coalescing operator (`??=`) instead of an assignment expression, as it is simpler to read.")
                .with_label(statement.span),
            [fixer
                .replace(statement.span, code)
                .with_message("Fix to nullish coalescing operator (`??=`).")],
        );
    }

    /// The value for the left side of `??`, or `None` if `??` would mean something else.
    ///
    /// @param `present` - The expression that the code uses if the value is there.
    /// @param `compared` - Both sides of each comparison in the test. Empty if the test compares
    /// nothing.
    fn find_left_node<'a>(
        &self,
        node: &AstNode<'a>,
        test: AstKind<'a>,
        present: AstKind<'a>,
        compared: &[AstKind<'a>],
        check: NullishCheck,
        ctx: &LintContext<'a>,
    ) -> Option<AstKind<'a>> {
        if compared.is_empty() {
            let left = match test {
                AstKind::UnaryExpression(it) => without_parentheses(&it.argument),
                test => test,
            };
            return (is_similar_member_access(left, present)
                && self.is_truthiness_check_eligible(node, left, ctx))
            .then_some(left);
        }
        let mut left = None;
        let (mut has_null, mut has_undefined) = (false, false);
        for part in compared {
            if matches!(part, AstKind::NullLiteral(_)) {
                has_null = true;
            } else if is_undefined_identifier(*part) {
                has_undefined = true;
            } else if is_similar_member_access(*part, present) {
                // The first one has all the `?.` that are needed
                left = left.or(Some(*part));
            } else {
                return None;
            }
        }
        let left = left?;
        let is_fixable = if has_null == has_undefined {
            has_null
        } else if matches!(
            check,
            NullishCheck::Compare(BinaryOperator::Equality | BinaryOperator::Inequality)
        ) {
            true
        } else {
            // The code checks one of the two, which is enough if the type leaves out the other
            let ty = ctx.types().type_at(left);
            let mut checker = ctx.types().checker();
            let mut parts = union_constituents(&ty).to_vec();
            for part in union_constituents(&ty) {
                if is_type_flag_set(*part, TypeFlags::Instantiable) {
                    let constraint = checker.get_base_constraint_of_type(*part)?;
                    parts.extend(union_constituents(&constraint));
                }
            }
            let has_flag = |flags| parts.iter().any(|part| is_type_flag_set(*part, flags));
            let other = if has_undefined { TypeFlags::Null } else { TypeFlags::Undefined };
            !has_flag(TypeFlags::Any | TypeFlags::Unknown) && !has_flag(other)
        };
        is_fixable.then_some(left)
    }
}

fn without_parentheses<'a>(expression: &'a Expression<'a>) -> AstKind<'a> {
    AstKind::from_expression(unparenthesized(expression))
}

/// Reads how a condition checks a value, and what it compares.
fn parse_test(test: AstKind<'_>) -> Option<(NullishCheck, Vec<AstKind<'_>>)> {
    let sides = |it: &'_ BinaryExpression<'_>| it.operator;
    match test {
        _ if is_member_access_like(test) => Some((NullishCheck::Truthy, vec![])),
        AstKind::UnaryExpression(it) => (it.operator == UnaryOperator::LogicalNot
            && is_member_access_like(without_parentheses(&it.argument)))
        .then(|| (NullishCheck::Falsy, vec![])),
        AstKind::BinaryExpression(it) => it.operator.is_equality().then(|| {
            let compared = vec![without_parentheses(&it.left), without_parentheses(&it.right)];
            (NullishCheck::Compare(it.operator), compared)
        }),
        AstKind::LogicalExpression(it) => {
            let (Expression::BinaryExpression(left), Expression::BinaryExpression(right)) =
                (unparenthesized(&it.left), unparenthesized(&it.right))
            else {
                return None;
            };
            let (strict, loose) = match it.operator {
                LogicalOperator::Or => (BinaryOperator::StrictEquality, BinaryOperator::Equality),
                LogicalOperator::And => {
                    (BinaryOperator::StrictInequality, BinaryOperator::Inequality)
                }
                LogicalOperator::Coalesce => return None,
            };
            let compared = vec![
                without_parentheses(&left.left),
                without_parentheses(&left.right),
                without_parentheses(&right.left),
                without_parentheses(&right.right),
            ];
            let is_nullish = |node: &AstKind<'_>| {
                matches!(node, AstKind::NullLiteral(_)) || is_undefined_identifier(*node)
            };
            // `null == undefined` says nothing about a value
            if compared.chunks(2).any(|sides| sides.iter().all(is_nullish)) {
                return None;
            }
            let operators = [sides(left), sides(right)];
            let operator = if operators == [strict, strict] {
                strict
            } else if operators.iter().all(|it| [strict, loose].contains(it)) {
                loose
            } else {
                return None;
            };
            Some((NullishCheck::Compare(operator), compared))
        }
        _ => None,
    }
}

fn is_member_access_like(node: AstKind<'_>) -> bool {
    matches!(node, AstKind::ChainExpression(_))
        || identifier_name(node).is_some()
        || member_parts(node).is_some()
}

fn is_undefined_identifier(node: AstKind<'_>) -> bool {
    identifier_name(node) == Some("undefined")
}

fn is_logical_or(node: AstKind<'_>) -> bool {
    matches!(node, AstKind::LogicalExpression(it) if it.operator == LogicalOperator::Or)
}

/// The innermost pair of parentheses around a node.
///
/// Oxc has no node for them around the left side of an assignment, so this looks at the tokens.
fn parentheses_of(node: AstKind<'_>, ctx: &LintContext<'_>) -> Option<Span> {
    let source = ctx.source_code();
    let before = source.token_before(node.span().start)?;
    let after = source.token_after(node.span().end)?;
    (before.kind() == Kind::LParen && after.kind() == Kind::RParen)
        .then(|| Span::new(before.start(), after.end()))
}

/// Text of a node with the innermost pair of parentheses around it.
fn text_with_parentheses<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> &'a str {
    ctx.source_range(parentheses_of(node, ctx).unwrap_or_else(|| node.span()))
}

fn identifier_name(node: AstKind<'_>) -> Option<&str> {
    match node {
        AstKind::IdentifierReference(it) => Some(it.name.as_str()),
        AstKind::IdentifierName(it) => Some(it.name.as_str()),
        _ => None,
    }
}

/// Object and property of a member expression, and whether it has brackets.
fn member_parts(node: AstKind<'_>) -> Option<(AstKind<'_>, AstKind<'_>, bool)> {
    Some(match node {
        AstKind::StaticMemberExpression(it) => {
            (without_parentheses(&it.object), AstKind::IdentifierName(&it.property), false)
        }
        AstKind::PrivateFieldExpression(it) => {
            (without_parentheses(&it.object), AstKind::PrivateIdentifier(&it.field), false)
        }
        AstKind::ComputedMemberExpression(it) => {
            (without_parentheses(&it.object), without_parentheses(&it.expression), true)
        }
        _ => return None,
    })
}

/// Whether both nodes read the same members in the same order. `?.` and `.` count as the same.
fn is_similar_member_access(a: AstKind<'_>, b: AstKind<'_>) -> bool {
    let skip_chain = |node| match node {
        AstKind::ChainExpression(it) => match &it.expression {
            ChainElement::CallExpression(it) => AstKind::CallExpression(it),
            ChainElement::TSNonNullExpression(it) => AstKind::TSNonNullExpression(it),
            ChainElement::ComputedMemberExpression(it) => AstKind::ComputedMemberExpression(it),
            ChainElement::StaticMemberExpression(it) => AstKind::StaticMemberExpression(it),
            ChainElement::PrivateFieldExpression(it) => AstKind::PrivateFieldExpression(it),
        },
        node => node,
    };
    let (a, b) = (skip_chain(a), skip_chain(b));
    let (Some((a_object, a_property, a_computed)), Some((b_object, b_property, b_computed))) =
        (member_parts(a), member_parts(b))
    else {
        return is_node_equal(a, b);
    };
    if !is_similar_member_access(a_object, b_object) {
        return false;
    }
    if a_computed == b_computed {
        return is_node_equal(a_property, b_property);
    }
    // `a['b']` and `a.b`
    let is_named = |literal: AstKind<'_>, name: AstKind<'_>| {
        matches!(literal, AstKind::StringLiteral(it)
            if it.value.as_str().is_some() && it.value.as_str() == identifier_name(name))
    };
    is_named(a_property, b_property) || is_named(b_property, a_property)
}

/// `isNodeEqual`. It knows names, literals, `this` and members.
fn is_node_equal(a: AstKind<'_>, b: AstKind<'_>) -> bool {
    if let (Some(a), Some(b)) = (identifier_name(a), identifier_name(b)) {
        return a == b;
    }
    if let (Some((a_object, a_property, _)), Some((b_object, b_property, _))) =
        (member_parts(a), member_parts(b))
    {
        return is_node_equal(a_property, b_property) && is_node_equal(a_object, b_object);
    }
    match (a, b) {
        (AstKind::ThisExpression(_), AstKind::ThisExpression(_))
        | (AstKind::NullLiteral(_), AstKind::NullLiteral(_)) => true,
        (AstKind::StringLiteral(a), AstKind::StringLiteral(b)) => a.value == b.value,
        #[expect(clippy::float_cmp, reason = "the original compares with `===`")]
        (AstKind::NumericLiteral(a), AstKind::NumericLiteral(b)) => a.value == b.value,
        (AstKind::BooleanLiteral(a), AstKind::BooleanLiteral(b)) => a.value == b.value,
        (AstKind::BigIntLiteral(a), AstKind::BigIntLiteral(b)) => a.value == b.value,
        _ => false,
    }
}

/// Whether the value ends up in a call of the global `Boolean`.
fn is_boolean_constructor_context(node: NodeId, ctx: &LintContext<'_>) -> bool {
    let parent = estree_parent_node(node, ctx);
    if passes_value_to_parent(node, parent.kind()) {
        return is_boolean_constructor_context(parent.id(), ctx);
    }
    let AstKind::CallExpression(call) = parent.kind() else { return false };
    !call.arguments.is_empty()
        && matches!(unparenthesized(&call.callee), Expression::Identifier(it) if it.name == "Boolean")
        && ctx.scoping().find_binding(parent.scope_id(), "Boolean".into()).is_none()
}

/// Whether `&&` stands next to the `||`, also through other `||`.
fn is_mixed_logical_expression<'a>(
    node: &AstNode<'a>,
    left: AstKind<'a>,
    right: AstKind<'a>,
    ctx: &LintContext<'a>,
) -> bool {
    let mut seen = vec![];
    let mut queue = vec![estree_parent_node(node.id(), ctx).kind(), left, right];
    while let Some(current) = queue.pop() {
        if seen.contains(&current.node_id()) {
            continue;
        }
        seen.push(current.node_id());
        if let AstKind::LogicalExpression(it) = current {
            match it.operator {
                LogicalOperator::And => return true,
                LogicalOperator::Or => queue.extend([
                    estree_parent_node(it.node_id.get(), ctx).kind(),
                    without_parentheses(&it.left),
                    without_parentheses(&it.right),
                ]),
                LogicalOperator::Coalesce => {}
            }
        }
    }
    false
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferNullishCoalescing>();
}
