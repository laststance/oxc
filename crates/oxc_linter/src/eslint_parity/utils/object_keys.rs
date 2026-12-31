//! The order of object keys, as `sort-keys` of ESLint and its fork `sort-keys-fix` judge it.

use std::cmp::Ordering;

use cow_utils::CowUtils;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    StaticPropertyName,
    ast::{Expression, PropertyKey},
};
use oxc_syntax::number::ToJsString;

use crate::eslint_parity::utils::natural_compare::natural_compare;

/// Direction of the sort.
#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Order {
    #[default]
    Asc,
    Desc,
}

/// How two keys are compared.
#[derive(Debug, Clone, Copy)]
pub struct KeyOrder {
    pub order: Order,
    /// Sort `B` before `a`.
    pub case_sensitive: bool,
    /// Sort `a2` before `a10`.
    pub natural: bool,
}

impl KeyOrder {
    /// Whether `first` may stand before `second`.
    pub fn allows(self, first: &StaticPropertyName<'_>, second: &StaticPropertyName<'_>) -> bool {
        let units = |name: &StaticPropertyName<'_>| {
            let name = name.as_js_str();
            match name.as_str() {
                Some(text) if !self.case_sensitive => {
                    text.cow_to_lowercase().encode_utf16().collect::<Vec<_>>()
                }
                // A lone surrogate has no lowercase form
                _ => name.encode_utf16().collect(),
            }
        };
        let (mut first, mut second) = (units(first), units(second));
        if matches!(self.order, Order::Desc) {
            std::mem::swap(&mut first, &mut second);
        }
        // JavaScript compares strings by UTF-16 code units
        let ordering =
            if self.natural { natural_compare(&first, &second) } else { first.cmp(&second) };
        ordering != Ordering::Greater
    }

    /// The message about the key `name`, which should be before the key `previous`.
    pub fn message(
        self,
        name: &StaticPropertyName<'_>,
        previous: &StaticPropertyName<'_>,
    ) -> String {
        format!(
            "Expected object keys to be in {}{}{}ending order. '{}' should be before '{}'.",
            if self.natural { "natural " } else { "" },
            if self.case_sensitive { "" } else { "insensitive " },
            match self.order {
                Order::Asc => "asc",
                Order::Desc => "desc",
            },
            name.as_js_str().display(),
            previous.as_js_str().display(),
        )
    }
}

/// The name of a key, the way the originals' `getStaticPropertyName` and `key.name` give it.
pub fn property_name<'a>(key: &PropertyKey<'a>) -> Option<StaticPropertyName<'a>> {
    let Some(expression) = key.as_expression() else { return key.static_name() };
    match expression.without_parentheses() {
        // `[a]` counts as `a`
        Expression::Identifier(identifier) => Some(identifier.name.into()),
        Expression::StringLiteral(literal) => Some(literal.value.into()),
        Expression::NumericLiteral(literal) => {
            Some(StaticPropertyName::Owned(literal.value.to_js_compact_str()))
        }
        Expression::BigIntLiteral(literal) => Some(literal.value.as_str().into()),
        Expression::BooleanLiteral(literal) => {
            Some(if literal.value { "true" } else { "false" }.into())
        }
        Expression::NullLiteral(_) => Some("null".into()),
        Expression::RegExpLiteral(literal) => {
            Some(StaticPropertyName::Owned(literal.regex.to_string().into()))
        }
        Expression::TemplateLiteral(template) => template.single_quasi().map(Into::into),
        _ => None,
    }
}
