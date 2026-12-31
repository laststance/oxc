use bitflags::bitflags;
use cow_utils::CowUtils;
use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use oxc_ast::{AstKind, ast::*};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_type_aware::{
    checker::{Checker, LiteralValue, Type, TypeFlags},
    core::P,
};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        ts_api_utils::{
            call_signatures, is_true_literal_type, is_type_flag_set, is_type_parameter,
            union_constituents,
        },
        type_utils::is_type_array_type_or_union_of_array_types,
        typescript::{
            FunctionNode, constrained_type_of, estree_parent_node,
            find_truthiness_asserted_argument, is_array_method_call_with_predicate,
            is_strict_null_checks, report_no_strict_null_checks, unparenthesized,
        },
        typescript_wrapping_fixer::wrap_node,
    },
    fixer::{RuleFix, RuleFixer},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct StrictBooleanExpressions(Box<Config>);

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
#[expect(clippy::struct_excessive_bools, reason = "these are the options of the original")]
pub struct Config {
    /// Whether values of type `any` are fine.
    pub allow_any: bool,
    /// Whether values of an `enum` are fine.
    pub allow_enum: bool,
    /// Whether booleans that can be `null` or `undefined` are fine.
    pub allow_nullable_boolean: bool,
    /// Whether values of an `enum` that can be `null` or `undefined` are fine.
    pub allow_nullable_enum: bool,
    /// Whether numbers that can be `null` or `undefined` are fine.
    pub allow_nullable_number: bool,
    /// Whether objects, symbols and functions that can be `null` or `undefined` are fine.
    pub allow_nullable_object: bool,
    /// Whether strings that can be `null` or `undefined` are fine.
    pub allow_nullable_string: bool,
    /// Whether numbers are fine.
    pub allow_number: bool,
    /// Whether to run without `strictNullChecks`. The types are then too vague for useful reports.
    pub allow_rule_to_run_without_strict_null_checks_i_know_what_i_am_doing: bool,
    /// Whether strings are fine.
    pub allow_string: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            allow_any: false,
            allow_enum: false,
            allow_nullable_boolean: false,
            allow_nullable_enum: false,
            allow_nullable_number: false,
            allow_nullable_object: true,
            allow_nullable_string: false,
            allow_number: true,
            allow_rule_to_run_without_strict_null_checks_i_know_what_i_am_doing: false,
            allow_string: true,
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows some types where the code asks yes or no, such as in `if`, `while`, `!`, `&&` and
    /// the callback of `filter`.
    ///
    /// ### Why is this bad?
    ///
    /// JavaScript takes every value there. A check for "is it set" then also fails for `0` and for
    /// an empty string, which is often a mistake.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// declare const num: number | undefined;
    /// if (num) {
    ///   console.log('num is defined');
    /// }
    ///
    /// const foo = (bar?: boolean) => {
    ///   if (bar) {
    ///   }
    /// };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// declare const num: number | undefined;
    /// if (num != null) {
    ///   console.log('num is defined');
    /// }
    ///
    /// const foo = (bar?: boolean) => {
    ///   if (bar ?? false) {
    ///   }
    /// };
    /// ```
    StrictBooleanExpressions,
    typescript,
    pedantic,
    suggestion,
    tokens,
    types,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow certain types in boolean expressions.",
);

impl Rule for StrictBooleanExpressions {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        if !self.0.allow_rule_to_run_without_strict_null_checks_i_know_what_i_am_doing
            && !is_strict_null_checks(ctx.types())
        {
            report_no_strict_null_checks(ctx);
        }
        // A condition reaches the parts of `a && b` first, and they must not be checked again
        let mut seen = FxHashSet::default();
        for node in ctx.nodes() {
            match node.kind() {
                AstKind::CallExpression(it) => {
                    if let Some(argument) = find_truthiness_asserted_argument(it, ctx) {
                        self.traverse(argument, true, &mut seen, ctx);
                    }
                    if let Some(predicate) = it.arguments.first()
                        && is_array_method_call_with_predicate(it, ctx)
                    {
                        self.check_predicate(predicate, ctx);
                    }
                }
                AstKind::ConditionalExpression(it) => self.traverse(&it.test, true, &mut seen, ctx),
                AstKind::DoWhileStatement(it) => self.traverse(&it.test, true, &mut seen, ctx),
                AstKind::ForStatement(it) => {
                    if let Some(test) = &it.test {
                        self.traverse(test, true, &mut seen, ctx);
                    }
                }
                AstKind::IfStatement(it) => self.traverse(&it.test, true, &mut seen, ctx),
                AstKind::WhileStatement(it) => self.traverse(&it.test, true, &mut seen, ctx),
                AstKind::LogicalExpression(it) if it.operator != LogicalOperator::Coalesce => {
                    self.traverse_logical(it, false, &mut seen, ctx);
                }
                AstKind::UnaryExpression(it) if it.operator == UnaryOperator::LogicalNot => {
                    self.traverse(&it.argument, true, &mut seen, ctx);
                }
                _ => {}
            }
        }
    }
}

bitflags! {
    /// The kinds of values that the parts of a type stand for.
    #[derive(Clone, Copy, PartialEq, Eq)]
    struct Variants: u16 {
        const ANY = 1;
        const BOOLEAN = 1 << 1;
        const ENUM = 1 << 2;
        const NEVER = 1 << 3;
        const NULLISH = 1 << 4;
        const NUMBER = 1 << 5;
        const OBJECT = 1 << 6;
        const STRING = 1 << 7;
        const TRUTHY_BOOLEAN = 1 << 8;
        const TRUTHY_NUMBER = 1 << 9;
        const TRUTHY_STRING = 1 << 10;
        const NULLISH_BOOLEAN = Self::NULLISH.bits() | Self::BOOLEAN.bits();
        const NULLISH_STRING = Self::NULLISH.bits() | Self::STRING.bits();
        const NULLISH_NUMBER = Self::NULLISH.bits() | Self::NUMBER.bits();
        const NULLISH_OBJECT = Self::NULLISH.bits() | Self::OBJECT.bits();
        const NULLISH_ENUM = Self::NULLISH.bits() | Self::ENUM.bits();
        const NULLISH_TRUE = Self::NULLISH.bits() | Self::TRUTHY_BOOLEAN.bits();
        const NULLISH_TRUTHY_NUMBER = Self::NULLISH.bits() | Self::TRUTHY_NUMBER.bits();
        const NULLISH_TRUTHY_STRING = Self::NULLISH.bits() | Self::TRUTHY_STRING.bits();
        /// What the members of an `enum` can be.
        const MEMBERS = Self::NUMBER.bits() | Self::STRING.bits() | Self::TRUTHY_NUMBER.bits() | Self::TRUTHY_STRING.bits();
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Problem {
    Any,
    NullableBoolean,
    NullableEnum,
    NullableNumber,
    NullableObject,
    NullableString,
    Nullish,
    Number,
    Object,
    Other,
    String,
}

impl Problem {
    fn message(self, context: &str) -> String {
        let (value, advice) = match self {
            Self::Nullish => {
                return "Unexpected nullish value in conditional. The condition is always false."
                    .to_string();
            }
            Self::Other => {
                return "Unexpected value in conditional. A boolean expression is required."
                    .to_string();
            }
            Self::Any => ("any", "An explicit comparison or type conversion is required."),
            Self::NullableBoolean => {
                ("nullable boolean", "Please handle the nullish case explicitly.")
            }
            Self::NullableEnum => {
                ("nullable enum", "Please handle the nullish/zero/NaN cases explicitly.")
            }
            Self::NullableNumber => {
                ("nullable number", "Please handle the nullish/zero/NaN cases explicitly.")
            }
            Self::NullableObject => ("nullable object", "An explicit null check is required."),
            Self::NullableString => {
                ("nullable string", "Please handle the nullish/empty cases explicitly.")
            }
            Self::Number => ("number", "An explicit zero/NaN check is required."),
            Self::Object => ("object", "The condition is always true."),
            Self::String => ("string", "An explicit empty string check is required."),
        };
        format!("Unexpected {value} value in {context}. {advice}")
    }
}

impl StrictBooleanExpressions {
    /// @param `is_condition` - Whether the value decides something. The right side of `a && b()`
    /// as a statement does not.
    fn traverse<'a>(
        &self,
        expression: &'a Expression<'a>,
        is_condition: bool,
        seen: &mut FxHashSet<NodeId>,
        ctx: &LintContext<'a>,
    ) {
        let expression = unparenthesized(expression);
        if !seen.insert(AstKind::from_expression(expression).node_id()) {
            return;
        }
        if let Expression::LogicalExpression(it) = expression
            && it.operator != LogicalOperator::Coalesce
        {
            self.traverse_logical(it, is_condition, seen, ctx);
        } else if is_condition {
            self.check(expression, ctx);
        }
    }

    fn traverse_logical<'a>(
        &self,
        expression: &'a LogicalExpression<'a>,
        is_condition: bool,
        seen: &mut FxHashSet<NodeId>,
        ctx: &LintContext<'a>,
    ) {
        self.traverse(&expression.left, true, seen, ctx);
        self.traverse(&expression.right, is_condition, seen, ctx);
    }

    fn check<'a>(&self, expression: &'a Expression<'a>, ctx: &LintContext<'a>) {
        let ty = constrained_type_of(ctx.types(), expression);
        let variants = inspect_variants(&ctx.types().checker(), union_constituents(&ty));
        let Some(problem) = self.find_problem(variants) else { return };
        ctx.diagnostic_with_suggestions(
            OxcDiagnostic::warn(problem.message("conditional")).with_label(expression.span()),
            suggestions(expression, problem, ctx),
        );
    }

    /// Checks what the callback of an array method such as `filter` returns.
    fn check_predicate<'a>(&self, predicate: &'a Argument<'a>, ctx: &LintContext<'a>) {
        let types = ctx.types();
        let node = match predicate {
            Argument::SpreadElement(it) => AstKind::SpreadElement(it),
            predicate => AstKind::from_expression(unparenthesized(predicate.to_expression())),
        };
        let function = FunctionNode::of(node);
        if function.is_some_and(FunctionNode::is_async) {
            return ctx.diagnostic(
                OxcDiagnostic::warn(
                    "Predicate function should not be 'async'; expected a boolean return type.",
                )
                .with_label(node.span()),
            );
        }

        let ty = types.type_at(node);
        let mut parts: Vec<P<Type>> = vec![];
        let variants = {
            let mut checker = types.checker();
            for signature in call_signatures(&mut checker, ty) {
                let mut ty = checker.get_return_type_of_signature(*signature);
                if is_type_parameter(ty) {
                    ty = checker.get_base_constraint_of_type(ty).unwrap_or(ty);
                }
                for part in union_constituents(&ty) {
                    if !parts.contains(part) {
                        parts.push(*part);
                    }
                }
            }
            inspect_variants(&checker, &parts)
        };
        let Some(problem) = self.find_problem(variants) else { return };
        let mut fixes = vec![];
        if let AstKind::ArrowFunctionExpression(arrow) = node
            && let Some(body) = arrow.body.as_expression()
        {
            fixes = suggestions(unparenthesized(body), problem, ctx);
        }
        if let Some(function) = function
            && function.return_type().is_none()
        {
            let fix = annotate_return_type(function, ctx);
            fixes.extend(
                fix.map(|it| it.with_message("Add an explicit `boolean` return type annotation.")),
            );
        }
        ctx.diagnostic_with_suggestions(
            OxcDiagnostic::warn(problem.message("array predicate return type"))
                .with_label(node.span()),
            fixes,
        );
    }

    fn find_problem(&self, variants: Variants) -> Option<Problem> {
        let options = &*self.0;
        let unless = |is_allowed: bool, problem| (!is_allowed).then_some(problem);
        match variants {
            Variants::BOOLEAN
            | Variants::TRUTHY_BOOLEAN
            | Variants::NEVER
            | Variants::NULLISH_TRUE => None,
            Variants::NULLISH => Some(Problem::Nullish),
            Variants::NULLISH_BOOLEAN => {
                unless(options.allow_nullable_boolean, Problem::NullableBoolean)
            }
            // Only `null` and `undefined` are falsy here, so the check does what it says
            Variants::NULLISH_TRUTHY_NUMBER => unless(options.allow_number, Problem::Other),
            Variants::NULLISH_TRUTHY_STRING => unless(options.allow_string, Problem::Other),
            Variants::STRING | Variants::TRUTHY_STRING => {
                unless(options.allow_string, Problem::String)
            }
            Variants::NULLISH_STRING => {
                unless(options.allow_nullable_string, Problem::NullableString)
            }
            Variants::NUMBER | Variants::TRUTHY_NUMBER => {
                unless(options.allow_number, Problem::Number)
            }
            Variants::NULLISH_NUMBER => {
                unless(options.allow_nullable_number, Problem::NullableNumber)
            }
            Variants::OBJECT => Some(Problem::Object),
            Variants::NULLISH_OBJECT => {
                unless(options.allow_nullable_object, Problem::NullableObject)
            }
            Variants::ANY => unless(options.allow_any, Problem::Any),
            _ => match variants.difference(Variants::MEMBERS) {
                Variants::ENUM => unless(options.allow_enum, Problem::Other),
                Variants::NULLISH_ENUM => {
                    unless(options.allow_nullable_enum, Problem::NullableEnum)
                }
                _ => Some(Problem::Other),
            },
        }
    }
}

/// Types that are always falsy.
const NULLISH: TypeFlags = TypeFlags::Null.union(TypeFlags::VoidLike);
const NUMERIC: TypeFlags = TypeFlags::NumberLike.union(TypeFlags::BigIntLike);
/// Types that say too little about the value.
const VAGUE: TypeFlags = TypeFlags::TypeParameter.union(TypeFlags::Any).union(TypeFlags::Unknown);
/// Types that `inspect_variants` tells apart from objects.
const KNOWN: TypeFlags = NULLISH
    .union(NUMERIC)
    .union(VAGUE)
    .union(TypeFlags::BooleanLike)
    .union(TypeFlags::StringLike)
    .union(TypeFlags::Never);

fn inspect_variants(checker: &Checker, parts: &[P<Type>]) -> Variants {
    let any_is = |flags: TypeFlags| parts.iter().any(|part| is_type_flag_set(*part, flags));
    let with =
        |flags: TypeFlags| parts.iter().copied().filter(move |part| is_type_flag_set(*part, flags));
    let mut variants = Variants::empty();
    if any_is(NULLISH) {
        variants |= Variants::NULLISH;
    }
    // `boolean` is the union of `true` and `false`
    match with(TypeFlags::BooleanLike).collect::<Vec<_>>().as_slice() {
        [ty] if is_true_literal_type(checker, *ty) => variants |= Variants::TRUTHY_BOOLEAN,
        [_] | [_, _] => variants |= Variants::BOOLEAN,
        _ => {}
    }
    let mut strings = with(TypeFlags::StringLike).peekable();
    let has_strings = strings.peek().is_some();
    if has_strings {
        let is_truthy = strings.all(|ty| {
            is_type_flag_set(ty, TypeFlags::StringLiteral)
                && !matches!(ty.as_literal_type().value(), Some(LiteralValue::String("")))
        });
        variants |= if is_truthy { Variants::TRUTHY_STRING } else { Variants::STRING };
    }
    let mut numbers = with(NUMERIC).peekable();
    let has_numbers = numbers.peek().is_some();
    if has_numbers {
        let is_truthy = numbers.all(|ty| {
            is_type_flag_set(ty, TypeFlags::NumberLiteral)
                && !matches!(ty.as_literal_type().value(), Some(LiteralValue::Number(it)) if it.0 == 0.0)
        });
        variants |= if is_truthy { Variants::TRUTHY_NUMBER } else { Variants::NUMBER };
    }
    if (has_strings || has_numbers)
        && with(TypeFlags::StringLike)
            .chain(with(NUMERIC))
            .all(|ty| is_type_flag_set(ty, TypeFlags::EnumLike))
    {
        variants |= Variants::ENUM;
    }
    if parts.iter().any(|part| !is_type_flag_set(*part, KNOWN)) {
        // `boolean & { __brand: 'Foo' }`
        let is_branded_boolean = |part: &P<Type>| {
            part.is_intersection()
                && part
                    .types()
                    .iter()
                    .any(|it| is_type_flag_set(*it, TypeFlags::Boolean | TypeFlags::BooleanLiteral))
        };
        variants |=
            if parts.iter().any(is_branded_boolean) { Variants::BOOLEAN } else { Variants::OBJECT };
    }
    if any_is(VAGUE) {
        variants |= Variants::ANY;
    }
    if any_is(TypeFlags::Never) {
        variants |= Variants::NEVER;
    }
    variants
}

fn is_array_length<'a>(expression: &'a Expression<'a>, ctx: &LintContext<'a>) -> bool {
    // An array has no `#length`
    let Expression::StaticMemberExpression(member) = expression else { return false };
    member.property.name == "length" && {
        let ty = constrained_type_of(ctx.types(), &member.object);
        is_type_array_type_or_union_of_array_types(&ctx.types().checker(), ty)
    }
}

const CAST: &str = "Explicitly convert value to a boolean (`Boolean(value)`)";
const COMPARE_NULLISH: &str = "Change condition to check for null/undefined (`value != null`)";
const DEFAULT_FALSE: &str = "Explicitly treat nullish value the same as false (`value ?? false`)";
const DEFAULT_ZERO: &str = "Explicitly treat nullish value the same as 0 (`value ?? 0`)";
const DEFAULT_EMPTY: &str =
    "Explicitly treat nullish value the same as an empty string (`value ?? \"\"`)";
const COMPARE_TRUE: &str = "Change condition to check if true (`value === true`)";
const COMPARE_FALSE: &str = "Change condition to check if false (`value === false`)";
const COMPARE_ZERO: &str = "Change condition to check for 0 (`value !== 0`)";
const COMPARE_NAN: &str = "Change condition to check for NaN (`!Number.isNaN(value)`)";
const COMPARE_LENGTH: &str = "Change condition to check string's length (`value.length !== 0`)";
const COMPARE_EMPTY: &str = "Change condition to check for empty string (`value !== \"\"`)";
const ARRAY_IS_EMPTY: &str = "Change condition to check array's length (`value.length === 0`)";
const ARRAY_IS_NOT_EMPTY: &str = "Change condition to check array's length (`value.length > 0`)";

/// How a suggestion changes a condition.
///
/// The code has `_` for the value. `true` replaces the `!` in front of the value too.
type Change = (&'static str, &'static str, bool);

fn suggestions<'a>(
    expression: &'a Expression<'a>,
    problem: Problem,
    ctx: &LintContext<'a>,
) -> Vec<RuleFix> {
    let node = AstKind::from_expression(expression);
    let parent = estree_parent_node(node.node_id(), ctx).kind();
    let is_negated =
        matches!(parent, AstKind::UnaryExpression(it) if it.operator == UnaryOperator::LogicalNot);
    let changes: &[Change] = match (problem, is_negated) {
        (Problem::Any, _) => &[(CAST, "Boolean(_)", false)],
        (Problem::NullableBoolean, true) => {
            &[(DEFAULT_FALSE, "_ ?? false", false), (COMPARE_FALSE, "_ === false", true)]
        }
        (Problem::NullableBoolean, false) => {
            &[(DEFAULT_FALSE, "_ ?? false", false), (COMPARE_TRUE, "_ === true", false)]
        }
        (Problem::NullableEnum | Problem::NullableObject, true) => {
            &[(COMPARE_NULLISH, "_ == null", true)]
        }
        (Problem::NullableEnum | Problem::NullableObject, false) => {
            &[(COMPARE_NULLISH, "_ != null", false)]
        }
        (Problem::NullableNumber, true) => &[
            (COMPARE_NULLISH, "_ == null", true),
            (DEFAULT_ZERO, "_ ?? 0", false),
            (CAST, "!Boolean(_)", true),
        ],
        (Problem::NullableNumber, false) => &[
            (COMPARE_NULLISH, "_ != null", false),
            (DEFAULT_ZERO, "_ ?? 0", false),
            (CAST, "Boolean(_)", false),
        ],
        (Problem::NullableString, true) => &[
            (COMPARE_NULLISH, "_ == null", true),
            (DEFAULT_EMPTY, "_ ?? \"\"", false),
            (CAST, "!Boolean(_)", true),
        ],
        (Problem::NullableString, false) => &[
            (COMPARE_NULLISH, "_ != null", false),
            (DEFAULT_EMPTY, "_ ?? \"\"", false),
            (CAST, "Boolean(_)", false),
        ],
        (Problem::Number, _) if is_array_length(expression, ctx) => {
            if is_negated {
                &[(ARRAY_IS_EMPTY, "_ === 0", true)]
            } else {
                &[(ARRAY_IS_NOT_EMPTY, "_ > 0", false)]
            }
        }
        (Problem::Number, true) => &[
            (COMPARE_ZERO, "_ === 0", true),
            (COMPARE_NAN, "Number.isNaN(_)", true),
            (CAST, "!Boolean(_)", true),
        ],
        (Problem::Number, false) => &[
            (COMPARE_ZERO, "_ !== 0", false),
            (COMPARE_NAN, "!Number.isNaN(_)", false),
            (CAST, "Boolean(_)", false),
        ],
        (Problem::String, true) => &[
            (COMPARE_LENGTH, "_.length === 0", true),
            (COMPARE_EMPTY, "_ === \"\"", true),
            (CAST, "!Boolean(_)", true),
        ],
        (Problem::String, false) => &[
            (COMPARE_LENGTH, "_.length > 0", false),
            (COMPARE_EMPTY, "_ !== \"\"", false),
            (CAST, "Boolean(_)", false),
        ],
        (Problem::Nullish | Problem::Object | Problem::Other, _) => &[],
    };
    let fixer = RuleFixer::new(crate::fixer::FixKind::Suggestion, ctx);
    changes
        .iter()
        .map(|(message, template, replaces_negation)| {
            let target = if *replaces_negation { parent } else { node };
            let code = wrap_node(target, node, ctx, |code| {
                template.cow_replacen("_", code, 1).into_owned()
            });
            fixer.replace(target.span(), code).with_message(*message)
        })
        .collect()
}

/// Adds `: boolean` after the parameters.
fn annotate_return_type<'a>(function: FunctionNode<'a>, ctx: &LintContext<'a>) -> Option<RuleFix> {
    let source = ctx.source_code();
    let fixer = RuleFixer::new(crate::fixer::FixKind::Suggestion, ctx);
    let params = function.params();
    let this = match function {
        FunctionNode::Function(it) => it.this_param.as_ref().map(|it| it.span),
        FunctionNode::Arrow(_) => None,
    };
    let spans: Vec<Span> = this
        .into_iter()
        .chain(params.items.iter().map(|it| it.span))
        .chain(params.rest.iter().map(|it| it.span))
        .collect();
    let Some(last) = spans.last() else {
        let close = source
            .tokens_in(function.kind().span())
            .iter()
            .find(|token| token.kind() == Kind::RParen)?;
        return Some(fixer.insert_text_after_range(close.span(), ": boolean"));
    };
    // `x => x` has no parentheses, and the original takes `(x,) => x` for the same
    if let (FunctionNode::Arrow(_), [only]) = (function, spans.as_slice()) {
        let is_before =
            |it| source.token_before(only.start).is_some_and(|token| token.kind() == it);
        let is_after = |it| source.token_after(only.end).is_some_and(|token| token.kind() == it);
        if !is_before(Kind::LParen) || !is_after(Kind::RParen) {
            let fixer = fixer.for_multifix();
            let mut fixes = fixer.new_fix_with_capacity(2);
            fixes.push(fixer.insert_text_before_range(*only, "("));
            fixes.push(fixer.insert_text_after_range(*only, "): boolean"));
            return Some(fixes);
        }
    }
    let close = source.token_after_of(last.end, Kind::RParen)?;
    Some(fixer.insert_text_after_range(close.span(), ": boolean"))
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<StrictBooleanExpressions>();
}
