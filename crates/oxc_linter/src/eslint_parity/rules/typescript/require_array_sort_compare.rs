use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_type_aware::{
    checker::{Checker, Type},
    core::P,
};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ts_api_utils::union_constituents,
        type_utils::get_type_name,
        typescript::{
            constrained_type_of, is_static_member_access_of_value, member_object, unparenthesized,
        },
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct RequireArraySortCompare(Config);

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Whether arrays with only strings are fine without a function.
    ignore_string_arrays: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { ignore_string_arrays: true }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a function that compares two elements for `sort` and `toSorted`.
    ///
    /// ### Why is this bad?
    ///
    /// Without one, the array sorts its elements as text, so `10` comes before `9`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// const sorted = [9, 10].sort();
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// const sorted = [9, 10].sort((a, b) => a - b);
    /// ```
    RequireArraySortCompare,
    typescript,
    correctness,
    types,
    config = Config,
    version = "1.100.0",
    short_description =
        "Require `Array#sort` and `Array#toSorted` calls to always provide a `compareFunction`.",
);

impl Rule for RequireArraySortCompare {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn to_configuration(&self) -> Option<Result<serde_json::Value, serde_json::Error>> {
        Some(serde_json::to_value(&self.0))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::CallExpression(call) = node.kind() else { return };
        if !call.arguments.is_empty() {
            return;
        }
        let callee = unparenthesized(&call.callee);
        let Some(object) = member_object(callee) else { return };
        if !is_static_member_access_of_value(callee, &["sort", "toSorted"], ctx) {
            return;
        }
        let ty = constrained_type_of(ctx.types(), object);
        let mut checker = ctx.types().checker();
        let is_always_array = union_constituents(&ty).iter().all(|part| is_array(&checker, *part));
        if is_always_array && !(self.0.ignore_string_arrays && has_only_strings(&mut checker, ty)) {
            ctx.diagnostic(
                OxcDiagnostic::warn("Require 'compare' argument.").with_label(call.span),
            );
        }
    }
}

fn is_array(checker: &Checker, ty: P<Type>) -> bool {
    checker.is_array_type(ty) || ty.is_tuple_type()
}

fn has_only_strings(checker: &mut Checker, ty: P<Type>) -> bool {
    is_array(checker, ty)
        && checker.get_type_arguments(ty).iter().all(|element| {
            let constraint = checker.get_base_constraint_of_type(*element).unwrap_or(*element);
            get_type_name(checker, constraint) == "string"
        })
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<RequireArraySortCompare>();
}
