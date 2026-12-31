use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{ComputedMemberExpression, Expression},
};
use oxc_macros::declare_oxc_lint;
use oxc_type_aware::{
    ast::{Kind as TsKind, Symbol},
    checker::TypeFlags,
    core::P,
};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{
        rules::eslint::dot_notation::DotNotation as BaseRule,
        utils::{
            ts_api_utils::{get_properties, is_type_flag_set},
            type_utils::escaped_name,
            typescript::unparenthesized,
        },
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct DotNotation(Box<Options>);

#[derive(Debug, Default, Clone)]
struct Options {
    base: BaseRule,
    allow_index_signature_property_access: bool,
    allow_private_class_property_access: bool,
    allow_protected_class_property_access: bool,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
#[expect(
    clippy::struct_excessive_bools,
    clippy::struct_field_names,
    reason = "the options of the original"
)]
struct Config {
    /// Whether `a['b']` is fine if only an index signature has the name. The compiler option
    /// `noPropertyAccessFromIndexSignature` turns it on, too.
    allow_index_signature_property_access: bool,
    /// Whether `a.class` is fine. Without it, keywords have to be in brackets.
    allow_keywords: bool,
    /// Pattern of names that are fine in brackets.
    allow_pattern: String,
    /// Whether private members of a class are fine in brackets.
    allow_private_class_property_access: bool,
    /// Whether protected members of a class are fine in brackets.
    allow_protected_class_property_access: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            allow_index_signature_property_access: false,
            allow_keywords: true,
            allow_pattern: String::new(),
            allow_private_class_property_access: false,
            allow_protected_class_property_access: false,
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires `a.b` instead of `a['b']`.
    ///
    /// Unlike the rule of ESLint, it knows types. It can leave private members and names of an index
    /// signature alone.
    ///
    /// ### Why is this bad?
    ///
    /// The dot is shorter and easier to read.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// const name = user['name'];
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// const name = user.name;
    /// const value = user[key];
    /// ```
    DotNotation,
    typescript,
    style,
    fix,
    tokens,
    types,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce dot notation whenever possible.",
);

impl Rule for DotNotation {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let config = serde_json::from_value::<DefaultRuleConfig<Config>>(value)?.into_inner();
        let base = BaseRule::new(config.allow_keywords, &config.allow_pattern)
            .map_err(serde::de::Error::custom)?;
        Ok(Self(Box::new(Options {
            base,
            allow_index_signature_property_access: config.allow_index_signature_property_access,
            allow_private_class_property_access: config.allow_private_class_property_access,
            allow_protected_class_property_access: config.allow_protected_class_property_access,
        })))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::ComputedMemberExpression(it) if self.is_allowed(it, ctx) => {}
            AstKind::ComputedMemberExpression(_) | AstKind::StaticMemberExpression(_) => {
                self.0.base.run(node, ctx);
            }
            _ => {}
        }
    }
}

impl DotNotation {
    /// Whether an option allows the brackets because of what the name stands for.
    fn is_allowed<'a>(
        &self,
        member: &'a ComputedMemberExpression<'a>,
        ctx: &LintContext<'a>,
    ) -> bool {
        let options = &self.0;
        let types = ctx.types();
        let allows_index_signature = options.allow_index_signature_property_access
            || types.program.options().no_property_access_from_index_signature.is_true();
        if !options.allow_private_class_property_access
            && !options.allow_protected_class_property_access
            && !allows_index_signature
        {
            return false;
        }
        let property = unparenthesized(&member.expression);
        let symbol = types.symbol_at(AstKind::from_expression(property));
        let object = types.type_of(&member.object);
        let mut checker = types.checker();
        let object = checker.get_non_nullable_type(object);
        let symbol = symbol.or_else(|| {
            let Expression::StringLiteral(name) = property else { return None };
            let properties = get_properties(&mut checker, types.program, object);
            properties.iter().copied().find(|it| name.value == escaped_name(*it).as_str())
        });
        let Some(symbol) = symbol else {
            return allows_index_signature
                && checker
                    .get_index_infos_of_type_exported(object)
                    .iter()
                    .any(|info| is_type_flag_set(info.key_type(), TypeFlags::StringLike));
        };
        match first_modifier(symbol) {
            Some(TsKind::PrivateKeyword) => options.allow_private_class_property_access,
            Some(TsKind::ProtectedKeyword) => options.allow_protected_class_property_access,
            _ => false,
        }
    }
}

/// The first word in front of the declaration, which does not have to be `private`.
fn first_modifier(symbol: P<Symbol>) -> Option<TsKind> {
    let declaration = symbol.declarations().first()?;
    declaration
        .modifier_nodes()
        .iter()
        .map(|modifier| modifier.kind())
        .find(|kind| *kind != TsKind::Decorator)
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<DotNotation>();
}
