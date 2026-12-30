use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use oxc_ast::{AstKind, ast::ReturnStatement};
use oxc_macros::declare_oxc_lint;
use oxc_type_aware::{
    ast::Node,
    checker::{Checker, Type, TypeFlags},
    core::P,
};

use crate::{
    context::LintContext,
    eslint_parity::{
        rules::eslint::consistent_return::{Reading, check_returns},
        utils::{
            ts_api_utils::{call_signatures, is_thenable_type, is_type_reference},
            type_utils::is_type_flag_set,
            typescript::FunctionNode,
        },
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct ConsistentReturn(Config);

#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Whether to treat a returned value of the type `undefined` like `return` without a value.
    treat_undefined_as_unspecified: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires that each `return` of a function has a value, or none of them.
    ///
    /// Unlike the rule of ESLint, it knows types. A function that returns `void` may have both.
    ///
    /// ### Why is this bad?
    ///
    /// A function that sometimes returns nothing often has a branch that the author forgot.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// function half(value: number) {
    ///   if (value % 2 === 1) return;
    ///   return value / 2;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// function half(value: number) {
    ///   if (value % 2 === 1) return null;
    ///   return value / 2;
    /// }
    /// ```
    ConsistentReturn,
    typescript,
    suspicious,
    types,
    config = Config,
    version = "1.100.0",
    short_description = "Require `return` statements to either always or never specify values.",
);

impl Rule for ConsistentReturn {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn to_configuration(&self) -> Option<Result<serde_json::Value, serde_json::Error>> {
        Some(serde_json::to_value(&self.0))
    }

    fn run_once(&self, ctx: &LintContext) {
        let is_option_on = self.0.treat_undefined_as_unspecified;
        check_returns(
            is_option_on,
            &|statement, function| self.read(statement, function, ctx),
            ctx,
        );
    }
}

impl ConsistentReturn {
    fn read<'a>(
        &self,
        statement: &'a ReturnStatement<'a>,
        function: AstKind<'a>,
        ctx: &LintContext<'a>,
    ) -> Reading {
        match &statement.argument {
            None if FunctionNode::of(function).is_some_and(|it| returns_void(it, ctx)) => {
                Reading::Skip
            }
            Some(argument)
                if self.0.treat_undefined_as_unspecified
                    && ctx.types().type_of(argument).flags() == TypeFlags::Undefined =>
            {
                Reading::WithoutValue
            }
            _ => Reading::AsWritten,
        }
    }
}

fn returns_void<'a>(function: FunctionNode<'a>, ctx: &LintContext<'a>) -> bool {
    let types = ctx.types();
    let node = types.ts_node(function.kind());
    let ty = types.type_at(function.kind());
    let mut checker = types.checker();
    call_signatures(&mut checker, ty).iter().any(|signature| {
        let ty = checker.get_return_type_of_signature(*signature);
        if function.is_async() {
            is_promise_of_void(&mut checker, node, ty)
        } else {
            is_type_flag_set(ty, TypeFlags::Void)
        }
    })
}

fn is_promise_of_void(checker: &mut Checker, node: P<Node>, ty: P<Type>) -> bool {
    if !is_type_reference(ty) || !is_thenable_type(checker, node, ty) {
        return false;
    }
    checker.get_type_arguments(ty).first().copied().is_some_and(|awaited| {
        is_type_flag_set(awaited, TypeFlags::Void) || is_promise_of_void(checker, node, awaited)
    })
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ConsistentReturn>();
}
