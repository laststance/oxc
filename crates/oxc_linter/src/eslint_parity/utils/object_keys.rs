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

/// The `natural-compare` package, which compares runs of digits as numbers.
fn natural_compare(a: &[u16], b: &[u16]) -> Ordering {
    // Ranks code units as `-`, `.`, `/`, digits, punctuation, upper case, lower case
    let rank = |text: &[u16], at: usize| -> u16 {
        let code = text.get(at).copied().unwrap_or(0);
        match code {
            0..=44 | 128.. => code,
            45 => 65,
            46..=47 => code - 1,
            48..=57 => code + 18,
            58..=64 => code - 11,
            65..=90 => code + 11,
            91..=96 => code - 37,
            97..=122 => code + 5,
            123..=127 => code - 63,
        }
    };
    let is_digit = |code: u16| (66..76).contains(&code);
    // The number that starts at `from`, and where it ends
    let number = |text: &[u16], from: usize| {
        let mut end = from + 1;
        while is_digit(rank(text, end)) {
            end += 1;
        }
        let digits = String::from_utf16_lossy(&text[from..end]);
        (digits.parse::<f64>().unwrap_or(f64::INFINITY), end)
    };

    if a == b {
        return Ordering::Equal;
    }
    let (mut at_a, mut at_b) = (0, 0);
    loop {
        let (code_a, code_b) = (rank(a, at_a), rank(b, at_b));
        // `0` does not start a number
        let (value_a, value_b) = if (67..76).contains(&code_a) && (67..76).contains(&code_b) {
            let (value_a, end_a) = number(a, at_a);
            let (value_b, end_b) = number(b, at_b);
            (at_a, at_b) = (end_a, end_b);
            (value_a, value_b)
        } else {
            (at_a, at_b) = (at_a + 1, at_b + 1);
            (f64::from(code_a), f64::from(code_b))
        };
        match value_a.partial_cmp(&value_b) {
            Some(Ordering::Equal) | None => {}
            Some(ordering) => return ordering,
        }
        // The end of `b` ends the search, and so does a NUL character in it
        if value_b == 0.0 {
            return Ordering::Equal;
        }
    }
}
