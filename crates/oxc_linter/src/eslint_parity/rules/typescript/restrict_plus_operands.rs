use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use oxc_ast::{AstKind, ast::*};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};
use oxc_type_aware::{
    ast::Node,
    checker::{Checker, Type, TypeFlags},
    core::P,
};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ts_api_utils::{is_object_type, type_constituents, union_constituents},
        type_utils::{TypeText, get_constrained_type_at_location, get_type_name, is_type_any_type},
        typescript::{assignment_target_node, unparenthesized},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct RestrictPlusOperands(Config);

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
#[expect(clippy::struct_excessive_bools, reason = "these are the options of the original")]
pub struct Config {
    /// Whether values of type `any` are fine.
    pub allow_any: bool,
    /// Whether values of type `boolean` are fine.
    pub allow_boolean: bool,
    /// Whether values that can be `null` or `undefined` are fine.
    pub allow_nullish: bool,
    /// Whether a number and a string may be added.
    pub allow_number_and_string: bool,
    /// Whether regular expressions are fine.
    pub allow_reg_exp: bool,
    /// Whether to skip `+=`.
    pub skip_compound_assignments: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            allow_any: true,
            allow_boolean: true,
            allow_nullish: true,
            allow_number_and_string: true,
            allow_reg_exp: true,
            skip_compound_assignments: false,
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires that both sides of `+` have the same type, and that this type is `bigint`, `number`
    /// or `string`. The options allow more types next to a string.
    ///
    /// ### Why is this bad?
    ///
    /// JavaScript turns other values into text or numbers before it adds them. The result is often
    /// not what the author meant, for example `[object Object]`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// let foo = 1n + 1;
    /// let bar = {} + 'text';
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// let foo = 1n + 1n;
    /// let bar = 1 + 5.5;
    /// let text = 'a' + 'b';
    /// ```
    RestrictPlusOperands,
    typescript,
    pedantic,
    types,
    config = Config,
    version = "1.100.0",
    short_description = "Require both operands of addition to be the same type and be `bigint`, `number`, or `string`.",
);

impl Rule for RestrictPlusOperands {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn to_configuration(&self) -> Option<Result<serde_json::Value, serde_json::Error>> {
        Some(serde_json::to_value(&self.0))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let types = ctx.types();
        match node.kind() {
            AstKind::BinaryExpression(it) if it.operator == BinaryOperator::Addition => {
                let left = unparenthesized(&it.left).span();
                let right = unparenthesized(&it.right).span();
                let left = (types.ts_expression(&it.left), left);
                self.check(it.span, left, (types.ts_expression(&it.right), right), ctx);
            }
            AstKind::AssignmentExpression(it)
                if it.operator == AssignmentOperator::Addition
                    && !self.0.skip_compound_assignments =>
            {
                let left = assignment_target_node(&it.left);
                let right = unparenthesized(&it.right).span();
                let left = (types.ts_node(left), left.span());
                self.check(it.span, left, (types.ts_expression(&it.right), right), ctx);
            }
            _ => {}
        }
    }
}

impl RestrictPlusOperands {
    fn check(
        &self,
        span: Span,
        left: (P<Node>, Span),
        right: (P<Node>, Span),
        ctx: &LintContext<'_>,
    ) {
        let mut checker = ctx.types().checker();
        let checker = &mut *checker;
        let left_type = type_of_operand(checker, left.0);
        let right_type = type_of_operand(checker, right.0);
        let addable = TypeFlags::BigIntLike | TypeFlags::NumberLike | TypeFlags::StringLike;
        if left_type == right_type && left_type.flags().intersects(addable) {
            return;
        }

        let string_like = self.string_like();
        let mut had_complaint = false;
        for (span, ty, other) in [(left.1, left_type, right_type), (right.1, right_type, left_type)]
        {
            let mut complain = |checker: &mut Checker, ty: P<Type>| {
                had_complaint = true;
                let ty = checker.type_text(ty);
                let message = format!(
                    "Invalid operand for a '+' operation. Operands must each be a number or {string_like}. Got `{ty}`."
                );
                ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
            };
            if self.is_forbidden(ty) {
                complain(checker, ty);
                continue;
            }
            for part in union_constituents(&ty) {
                let is_wrong = if get_type_name(checker, *part) == "RegExp" {
                    !self.0.allow_reg_exp || other.flags().intersects(TypeFlags::NumberLike)
                } else {
                    !self.0.allow_any && is_type_any_type(*part)
                        || type_constituents(part).iter().all(|part| is_object_type(*part))
                };
                if is_wrong {
                    complain(checker, *part);
                }
            }
        }
        if had_complaint {
            return;
        }

        let numeric = TypeFlags::NumberLike | TypeFlags::BigIntLike;
        for (ty, other) in [(left_type, right_type), (right_type, left_type)] {
            let message = if !self.0.allow_number_and_string
                && has_flag(ty, TypeFlags::StringLike)
                && has_flag(other, numeric)
            {
                format!("Operands of '+' operations must be a number or {string_like}.")
            } else if has_flag(ty, TypeFlags::NumberLike) && has_flag(other, TypeFlags::BigIntLike)
            {
                "Numeric '+' operations must either be both bigints or both numbers.".to_string()
            } else {
                continue;
            };
            let left = checker.type_text(left_type);
            let right = checker.type_text(right_type);
            let message = format!("{message} Got `{left}` + `{right}`.");
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
            return;
        }
    }

    fn is_forbidden(&self, ty: P<Type>) -> bool {
        let Config { allow_any, allow_boolean, allow_nullish, .. } = self.0;
        has_flag(ty, TypeFlags::ESSymbolLike | TypeFlags::Never | TypeFlags::Unknown)
            || !allow_any && has_flag(ty, TypeFlags::Any)
            || !allow_boolean && has_flag(ty, TypeFlags::BooleanLike)
            || !allow_nullish && has_flag(ty, TypeFlags::Null | TypeFlags::Undefined)
    }

    /// Names what may stand next to a string.
    fn string_like(&self) -> String {
        let names: Vec<&str> = [
            (self.0.allow_any, "`any`"),
            (self.0.allow_boolean, "`boolean`"),
            (self.0.allow_nullish, "`null`"),
            (self.0.allow_reg_exp, "`RegExp`"),
            (self.0.allow_nullish, "`undefined`"),
        ]
        .into_iter()
        .filter_map(|(is_allowed, name)| is_allowed.then_some(name))
        .collect();
        match names.as_slice() {
            [] => "string".to_string(),
            [name] => format!("string, allowing a string + {name}"),
            names => format!("string, allowing a string + any of: {}", names.join(", ")),
        }
    }
}

fn type_of_operand(checker: &mut Checker, node: P<Node>) -> P<Type> {
    let ty = get_constrained_type_at_location(checker, node);
    checker.get_base_type_of_literal_type(ty)
}

/// Whether the type, or a part of the union, has one of these flags.
fn has_flag(ty: P<Type>, flags: TypeFlags) -> bool {
    union_constituents(&ty).iter().any(|part| part.flags().intersects(flags))
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<RestrictPlusOperands>();
}
