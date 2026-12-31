use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};
use oxc_type_aware::{
    checker::{Checker, Type, TypeFlags},
    core::P,
};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        static_value::{Value, static_node_value, to_number, to_string},
        ts_api_utils::{intersection_constituents, is_type_flag_set, union_constituents},
        typescript::{
            argument_node, constrained_type_of, is_static_member_access_of_value, member_object,
            member_property, skip_chain_expression, unparenthesized,
        },
    },
    fixer::RuleFixer,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct PreferFind;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `filter(…)[0]` and `filter(…).at(0)` on an array.
    ///
    /// ### Why is this bad?
    ///
    /// `find` stops at the first element that fits, and `filter` always goes through all of them.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// [1, 2, 3].filter(x => x > 1)[0];
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// [1, 2, 3].find(x => x > 1);
    /// ```
    PreferFind,
    typescript,
    perf,
    suggestion,
    tokens,
    types,
    version = "1.100.0",
    short_description =
        "Enforce the use of Array.prototype.find() over Array.prototype.filter() followed by [0].",
);

impl Rule for PreferFind {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let (span, object) = match node.kind() {
            // `filtered.at(0)`
            AstKind::CallExpression(call) => {
                let [index] = call.arguments.as_slice() else { return };
                let callee = unparenthesized(&call.callee);
                let is_optional = match callee {
                    Expression::StaticMemberExpression(it) => it.optional,
                    Expression::ComputedMemberExpression(it) => it.optional,
                    _ => return,
                };
                if is_optional
                    || !is_static_member_access_of_value(callee, &["at"], ctx)
                    || !static_node_value(argument_node(index), ctx).is_some_and(|it| is_zero(&it))
                {
                    return;
                }
                let Some(object) = member_object(callee) else { return };
                (call.span, object)
            }
            // `filtered[0]`
            AstKind::ComputedMemberExpression(member) if !member.optional => {
                let key = AstKind::from_expression(unparenthesized(&member.expression));
                let is_zero = static_node_value(key, ctx)
                    .is_some_and(|value| to_string(&value).is_some_and(|text| text == "0"));
                if !is_zero {
                    return;
                }
                (member.span, &member.object)
            }
            _ => return,
        };
        let filters = filter_names(object, ctx);
        if filters.is_empty() {
            return;
        }
        let diagnostic =
            OxcDiagnostic::warn("Prefer .find(...) instead of .filter(...)[0].").with_label(span);
        ctx.diagnostic_with_suggestion(diagnostic, |fixer: RuleFixer<'_, 'a>| {
            let fixer = fixer.for_multifix();
            let mut fix = fixer.new_fix_with_capacity(filters.len() + 1);
            for (name, is_in_brackets) in filters {
                fix.push(fixer.replace(name, if is_in_brackets { "\"find\"" } else { "find" }));
            }
            let source = ctx.source_code();
            let end = unparenthesized(object).span().end;
            // The object can be in parentheses, so the `.` or `[` can come later
            let access = source.tokens_in(Span::new(end, span.end));
            let access = access.iter().find(|token| matches!(source.value(token), "." | "["));
            if let Some(access) = access {
                fix.push(fixer.delete_range(Span::new(access.start(), span.end)));
            }
            fix.with_message("Use .find(...) instead of .filter(...)[0].")
        });
    }
}

/// How `Array#at` reads its argument.
fn is_zero(value: &Value) -> bool {
    let number = match value {
        Value::Symbol(_) => return false,
        Value::BigInt(digits) => digits.parse().unwrap_or(f64::NAN),
        value => to_number(value).unwrap_or(f64::NAN),
    };
    number.is_nan() || number.trunc() == 0.0
}

/// Places of `filter` in the calls that can give the array, and whether each is in brackets.
///
/// It is empty if some part of the expression is not the result of `filter`.
fn filter_names<'a>(expression: &'a Expression<'a>, ctx: &LintContext<'a>) -> Vec<(Span, bool)> {
    match skip_chain_expression(expression) {
        AstKind::SequenceExpression(it) => {
            it.expressions.last().map_or_else(Vec::new, |last| filter_names(last, ctx))
        }
        AstKind::ConditionalExpression(it) => {
            let mut names = filter_names(&it.consequent, ctx);
            let others = filter_names(&it.alternate, ctx);
            if names.is_empty() || others.is_empty() {
                return vec![];
            }
            names.extend(others);
            names
        }
        AstKind::CallExpression(it) if !it.optional => {
            let callee = unparenthesized(&it.callee);
            let (Some(object), Some(name)) = (member_object(callee), member_property(callee))
            else {
                return vec![];
            };
            if !is_static_member_access_of_value(callee, &["filter"], ctx) {
                return vec![];
            }
            let ty = constrained_type_of(ctx.types(), object);
            if !is_arrayish(&ctx.types().checker(), ty) {
                return vec![];
            }
            vec![(name.span(), matches!(callee, Expression::ComputedMemberExpression(_)))]
        }
        _ => vec![],
    }
}

/// Whether the type is an array, and apart from that only `null` or `undefined`.
fn is_arrayish(checker: &Checker, ty: P<Type>) -> bool {
    let mut has_array = false;
    for part in union_constituents(&ty) {
        if is_type_flag_set(*part, TypeFlags::Null | TypeFlags::Undefined) {
            continue;
        }
        if !intersection_constituents(part)
            .iter()
            .all(|part| checker.is_array_type(*part) || part.is_tuple_type())
        {
            return false;
        }
        has_array = true;
    }
    has_array
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferFind>();
}
