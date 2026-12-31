//! `naming-convention-utils/format.ts`, the predefined formats.

use cow_utils::CowUtils;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema)]
pub enum Format {
    #[serde(rename = "camelCase")]
    Camel,
    /// Without two capitals in a row.
    #[serde(rename = "strictCamelCase")]
    StrictCamel,
    #[serde(rename = "PascalCase")]
    Pascal,
    /// Without two capitals in a row.
    #[serde(rename = "StrictPascalCase")]
    StrictPascal,
    #[serde(rename = "snake_case")]
    Snake,
    #[serde(rename = "UPPER_CASE")]
    Upper,
}

impl Format {
    /// The name in the options, which messages use too.
    pub fn name(self) -> &'static str {
        match self {
            Self::Camel => "camelCase",
            Self::StrictCamel => "strictCamelCase",
            Self::Pascal => "PascalCase",
            Self::StrictPascal => "StrictPascalCase",
            Self::Snake => "snake_case",
            Self::Upper => "UPPER_CASE",
        }
    }

    pub fn is_match(self, name: &str) -> bool {
        let Some(first) = name.chars().next() else { return true };
        // JavaScript cannot change the case of half an emoji, so such a start fits both cases
        let is_emoji = first.len_utf16() == 2;
        let starts_upper = is_emoji || first.to_uppercase().eq([first]);
        let starts_lower = is_emoji || first.to_lowercase().eq([first]);
        match self {
            Self::Camel => starts_lower && !name.contains('_'),
            Self::StrictCamel => starts_lower && has_strict_humps(name, false),
            Self::Pascal => starts_upper && !name.contains('_'),
            Self::StrictPascal => starts_upper && has_strict_humps(name, true),
            Self::Snake => name.cow_to_lowercase() == name && has_single_underscores(name),
            Self::Upper => name.cow_to_uppercase() == name && has_single_underscores(name),
        }
    }
}

/// `hasStrictCamelHumps`, whether no capital follows another one.
fn has_strict_humps(name: &str, mut is_upper: bool) -> bool {
    if name.starts_with('_') {
        return false;
    }
    for char in name.chars().skip(1) {
        if char == '_' {
            return false;
        }
        let is_capital =
            char <= '\u{ffff}' && char.to_uppercase().eq([char]) && !char.to_lowercase().eq([char]);
        if is_upper && is_capital {
            return false;
        }
        is_upper = is_capital;
    }
    true
}

/// `validateUnderscores`, whether each underscore stands alone between other characters.
fn has_single_underscores(name: &str) -> bool {
    !name.starts_with('_') && !name.ends_with('_') && !name.contains("__")
}
