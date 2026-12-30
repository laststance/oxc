use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;
use oxc_type_aware::{
    checker::{Type, TypeFlags},
    core::P,
};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ts_api_utils::number_index_type,
        type_utils::{
            TypeOrValueSpecifier, TypeText, get_type_name, is_type_any_type, is_type_flag_set,
            is_type_never_type, type_matches_some_specifier,
        },
        typescript::{constrained_type_of, matches_type_or_base_type, unparenthesized},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct RestrictTemplateExpressions(Box<Config>);

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
#[expect(clippy::struct_excessive_bools, reason = "these are the options of the original")]
pub struct Config {
    /// Types that are fine in a template.
    pub allow: Vec<TypeOrValueSpecifier>,
    /// Whether values of type `any` are fine.
    pub allow_any: bool,
    /// Whether arrays are fine, if their elements are.
    pub allow_array: bool,
    /// Whether values of type `boolean` are fine.
    pub allow_boolean: bool,
    /// Whether values that can be `null` or `undefined` are fine.
    pub allow_nullish: bool,
    /// Whether numbers are fine.
    pub allow_number: bool,
    /// Whether regular expressions are fine.
    pub allow_reg_exp: bool,
    /// Whether values of type `never` are fine.
    pub allow_never: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            allow: vec![TypeOrValueSpecifier::from_lib(&["Error", "URL", "URLSearchParams"])],
            allow_any: true,
            allow_array: false,
            allow_boolean: true,
            allow_nullish: true,
            allow_number: true,
            allow_reg_exp: true,
            allow_never: false,
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Restricts which types can stand in `${}` of a template literal. Strings are always fine, the
    /// options decide about the other types.
    ///
    /// ### Why is this bad?
    ///
    /// JavaScript turns every value into text there. An object becomes `[object Object]`, and an
    /// array becomes a list with commas.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// const arg1 = [1, 2];
    /// const msg1 = `arg1 = ${arg1}`;
    ///
    /// const arg2 = { name: 'Foo' };
    /// const msg2 = `arg2 = ${arg2 || null}`;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// const arg = 'foo';
    /// const msg1 = `arg = ${arg}`;
    /// const msg2 = `arg = ${arg || 'default'}`;
    /// ```
    RestrictTemplateExpressions,
    typescript,
    pedantic,
    types,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce template literal expressions to be of `string` type.",
);

impl Rule for RestrictTemplateExpressions {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn to_configuration(&self) -> Option<Result<serde_json::Value, serde_json::Error>> {
        Some(serde_json::to_value(&*self.0))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::TemplateLiteral(template) = node.kind() else { return };
        if matches!(ctx.nodes().parent_kind(node.id()), AstKind::TaggedTemplateExpression(_)) {
            return;
        }
        for expression in &template.expressions {
            let ty = constrained_type_of(ctx.types(), expression);
            if self.is_allowed(ty, ctx) {
                continue;
            }
            let ty = ctx.types().checker().type_text(ty);
            let message = format!("Invalid type \"{ty}\" of template literal expression.");
            let span = unparenthesized(expression).span();
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
        }
    }
}

impl RestrictTemplateExpressions {
    fn is_allowed(&self, ty: P<Type>, ctx: &LintContext<'_>) -> bool {
        if ty.is_union() {
            return ty.types().iter().all(|part| self.is_allowed(*part, ctx));
        }
        if ty.is_intersection() {
            return ty.types().iter().any(|part| self.is_allowed(*part, ctx));
        }
        let config = &*self.0;
        let types = ctx.types();
        if is_type_flag_set(ty, TypeFlags::StringLike)
            || matches_type_or_base_type(types, ty, &mut |ty| {
                type_matches_some_specifier(types, ty, &config.allow)
            })
            || config.allow_any && is_type_any_type(ty)
            || config.allow_boolean && is_type_flag_set(ty, TypeFlags::BooleanLike)
            || config.allow_nullish && is_type_flag_set(ty, TypeFlags::Null | TypeFlags::Undefined)
            || config.allow_number
                && is_type_flag_set(ty, TypeFlags::NumberLike | TypeFlags::BigIntLike)
            || config.allow_never && is_type_never_type(ty)
        {
            return true;
        }
        if config.allow_array {
            let element = {
                let mut checker = types.checker();
                (checker.is_array_type(ty) || ty.is_tuple_type())
                    .then(|| number_index_type(&mut checker, ty))
                    .flatten()
            };
            if element.is_some_and(|element| self.is_allowed(element, ctx)) {
                return true;
            }
        }
        config.allow_reg_exp && get_type_name(&mut types.checker(), ty) == "RegExp"
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<RestrictTemplateExpressions>();
}
