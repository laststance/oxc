use oxc_ast::{AstKind, ast::TSSignature};
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        ast_utils::get_static_property_name,
        sort_keys_custom_order::{Member, SortOptions, check_order, is_ignored},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, serde::Deserialize)]
pub struct TypeKeys(Box<SortOptions>);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires the keys of an interface or a type literal to be sorted: the keys in
    /// `orderedKeys` first, then the rest.
    ///
    /// ### Why is this bad?
    ///
    /// Keys in no order take longer to find and cause more merge conflicts.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// type Point = { y: number; x: number };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// type Point = { x: number; y: number };
    /// ```
    TypeKeys,
    sort_keys_custom_order,
    style,
    tokens,
    fix = fix,
    config = SortOptions,
    version = "1.100.0",
    short_description = "Require type keys to be sorted in a custom order.",
);

impl Rule for TypeKeys {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<SortOptions>>(value)
            .map(|options| Self(Box::new(options.into_inner())))
    }

    fn run_once<'a>(&self, ctx: &LintContext<'a>) {
        if is_ignored(&self.0.ignore, ctx) {
            return;
        }
        for node in ctx.nodes() {
            let signatures = match node.kind() {
                AstKind::TSInterfaceBody(body) => &body.body,
                AstKind::TSTypeLiteral(literal) => &literal.members,
                _ => continue,
            };
            // Only properties have a name here. A method splits the list.
            let members = signatures.iter().map(|signature| Member {
                name: match signature {
                    TSSignature::TSPropertySignature(property) => {
                        get_static_property_name(&property.key)
                    }
                    _ => None,
                },
                span: signature.span(),
            });
            check_order(members, "type", &self.0.ordered_keys, self.0.sorting, true, ctx);
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<TypeKeys>();
}
