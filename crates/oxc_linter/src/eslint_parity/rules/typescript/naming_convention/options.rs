//! `naming-convention-utils/enums.ts` and `parse-options.ts`.

use std::cmp::Reverse;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::eslint_parity::utils::ecma_regex::EcmaRegex;

use super::format::Format;

/// What a name belongs to.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum Selector {
    Variable,
    Function,
    Parameter,
    ParameterProperty,
    ClassicAccessor,
    EnumMember,
    ClassMethod,
    ObjectLiteralMethod,
    TypeMethod,
    ClassProperty,
    ObjectLiteralProperty,
    TypeProperty,
    AutoAccessor,
    Class,
    Interface,
    TypeAlias,
    Enum,
    TypeParameter,
    Import,
    Default,
    VariableLike,
    MemberLike,
    TypeLike,
    Method,
    Property,
    Accessor,
}

impl Selector {
    /// The single selectors, each at the place of its bit.
    pub const SINGLE: [(Self, &'static str); 19] = [
        (Self::Variable, "Variable"),
        (Self::Function, "Function"),
        (Self::Parameter, "Parameter"),
        (Self::ParameterProperty, "Parameter Property"),
        (Self::ClassicAccessor, "Classic Accessor"),
        (Self::EnumMember, "Enum Member"),
        (Self::ClassMethod, "Class Method"),
        (Self::ObjectLiteralMethod, "Object Literal Method"),
        (Self::TypeMethod, "Type Method"),
        (Self::ClassProperty, "Class Property"),
        (Self::ObjectLiteralProperty, "Object Literal Property"),
        (Self::TypeProperty, "Type Property"),
        (Self::AutoAccessor, "Auto Accessor"),
        (Self::Class, "Class"),
        (Self::Interface, "Interface"),
        (Self::TypeAlias, "Type Alias"),
        (Self::Enum, "Enum"),
        (Self::TypeParameter, "Type Parameter"),
        (Self::Import, "Import"),
    ];

    /// The single selectors that this one stands for.
    fn members(self) -> &'static [Self] {
        match self {
            Self::VariableLike => &[Self::Variable, Self::Function, Self::Parameter],
            Self::MemberLike => &[
                Self::ClassProperty,
                Self::ObjectLiteralProperty,
                Self::TypeProperty,
                Self::ParameterProperty,
                Self::EnumMember,
                Self::ClassMethod,
                Self::ObjectLiteralMethod,
                Self::TypeMethod,
                Self::ClassicAccessor,
                Self::AutoAccessor,
            ],
            Self::TypeLike => {
                &[Self::Class, Self::Interface, Self::TypeAlias, Self::Enum, Self::TypeParameter]
            }
            Self::Method => &[Self::ClassMethod, Self::ObjectLiteralMethod, Self::TypeMethod],
            Self::Property => {
                &[Self::ClassProperty, Self::ObjectLiteralProperty, Self::TypeProperty]
            }
            Self::Accessor => &[Self::ClassicAccessor, Self::AutoAccessor],
            _ => &[],
        }
    }

    pub fn is_group(self) -> bool {
        self == Self::Default || !self.members().is_empty()
    }

    /// The number of the original, one bit for each single selector.
    fn bits(self) -> i32 {
        if self == Self::Default {
            return -1;
        }
        if self.is_group() {
            return self.members().iter().map(|member| member.bits()).sum();
        }
        1 << (self as i32)
    }

    /// Whether options for this selector can ask for types.
    pub fn can_have_types(self) -> bool {
        matches!(
            self,
            Self::Variable
                | Self::Parameter
                | Self::ClassProperty
                | Self::ObjectLiteralProperty
                | Self::TypeProperty
                | Self::ParameterProperty
                | Self::ClassicAccessor
        )
    }

    /// Modifiers that the schema lets options for this selector have.
    fn allowed_modifiers(self) -> &'static [Modifier] {
        use Modifier as M;
        const MEMBER: &[Modifier] = &[
            M::Abstract,
            M::Private,
            M::HashPrivate,
            M::Protected,
            M::Public,
            M::Readonly,
            M::RequiresQuotes,
            M::Static,
            M::Override,
            M::Async,
        ];
        const CLASS_PROPERTY: &[Modifier] = &[
            M::Abstract,
            M::Private,
            M::HashPrivate,
            M::Protected,
            M::Public,
            M::Readonly,
            M::RequiresQuotes,
            M::Static,
            M::Override,
        ];
        const METHOD: &[Modifier] = &[
            M::Abstract,
            M::Private,
            M::HashPrivate,
            M::Protected,
            M::Public,
            M::RequiresQuotes,
            M::Static,
            M::Override,
            M::Async,
        ];
        const ACCESSOR: &[Modifier] = &[
            M::Abstract,
            M::Private,
            M::Protected,
            M::Public,
            M::RequiresQuotes,
            M::Static,
            M::Override,
        ];
        match self {
            Self::Default => Modifier::ALL,
            Self::VariableLike => &[M::Unused, M::Async],
            Self::Variable => {
                &[M::Const, M::Destructured, M::Exported, M::Global, M::Unused, M::Async]
            }
            Self::Function => &[M::Exported, M::Global, M::Unused, M::Async],
            Self::Parameter => &[M::Destructured, M::Unused],
            Self::MemberLike | Self::Property => MEMBER,
            Self::ClassProperty => CLASS_PROPERTY,
            Self::ObjectLiteralProperty | Self::TypeMethod => &[M::Public, M::RequiresQuotes],
            Self::TypeProperty => &[M::Public, M::Readonly, M::RequiresQuotes],
            Self::ParameterProperty => &[M::Private, M::Protected, M::Public, M::Readonly],
            Self::ClassMethod | Self::Method => METHOD,
            Self::ObjectLiteralMethod => &[M::Public, M::RequiresQuotes, M::Async],
            Self::ClassicAccessor | Self::AutoAccessor | Self::Accessor => ACCESSOR,
            Self::EnumMember => &[M::RequiresQuotes],
            Self::TypeLike | Self::Class => &[M::Abstract, M::Exported, M::Unused],
            Self::Interface | Self::TypeAlias | Self::Enum => &[M::Exported, M::Unused],
            Self::TypeParameter => &[M::Unused],
            Self::Import => &[M::Default, M::Namespace],
        }
    }
}

/// How something is declared. The place in the list is the bit of the original.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Modifier {
    Const,
    Readonly,
    Static,
    Public,
    Protected,
    Private,
    #[serde(rename = "#private")]
    HashPrivate,
    Abstract,
    Destructured,
    Global,
    Exported,
    Unused,
    RequiresQuotes,
    Override,
    Async,
    Default,
    Namespace,
}

impl Modifier {
    const ALL: &'static [Self] = &[
        Self::Const,
        Self::Readonly,
        Self::Static,
        Self::Public,
        Self::Protected,
        Self::Private,
        Self::HashPrivate,
        Self::Abstract,
        Self::Destructured,
        Self::Global,
        Self::Exported,
        Self::Unused,
        Self::RequiresQuotes,
        Self::Override,
        Self::Async,
        Self::Default,
        Self::Namespace,
    ];
}

/// A set of [`Modifier`].
#[derive(Debug, Default, Clone, Copy)]
pub struct Modifiers(u32);

impl Modifiers {
    pub fn add(&mut self, modifier: Modifier) {
        self.0 |= 1 << (modifier as u32);
    }

    pub fn add_if(&mut self, condition: bool, modifier: Modifier) {
        if condition {
            self.add(modifier);
        }
    }

    pub fn with(mut self, modifier: Modifier) -> Self {
        self.add(modifier);
        self
    }

    pub fn has(self, modifier: Modifier) -> bool {
        self.0 & (1 << (modifier as u32)) != 0
    }

    fn has_all(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
}

/// Type of a value. The bits follow those of [`Modifier`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TypeModifier {
    Boolean,
    String,
    Number,
    Function,
    Array,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Underscore {
    Forbid,
    Allow,
    Require,
    RequireDouble,
    AllowDouble,
    AllowSingleOrDouble,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MatchRegex {
    /// Whether the name has to match or must not.
    r#match: bool,
    /// A JavaScript regular expression, read with the flag `u`.
    regex: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Filter {
    /// A regular expression that the name has to match.
    Text(String),
    Regex(MatchRegex),
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Selectors {
    One(Selector),
    Many(Vec<Selector>),
}

/// The names that a convention is for, and what they have to look like.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Convention {
    /// What the names belong to.
    pub selector: Selectors,
    /// Formats of which a name has to have one. `null` allows every format.
    #[serde(deserialize_with = "Option::deserialize")]
    pub format: Option<Vec<Format>>,
    /// A regular expression for the name without its underscores and affixes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom: Option<MatchRegex>,
    /// Leaves out names that do not match.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<Filter>,
    /// The original takes a text here and never uses it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leading_underscore: Option<Underscore>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trailing_underscore: Option<Underscore>,
    /// Starts of which a name has to have one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prefix: Vec<String>,
    /// Ends of which a name has to have one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub suffix: Vec<String>,
    /// Only names that are declared in all of these ways.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modifiers: Vec<Modifier>,
    /// Only names with a value of one of these types.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub types: Option<Vec<TypeModifier>>,
}

/// `NormalizedSelector`, a convention for one selector.
#[derive(Debug, Clone)]
pub struct Rule {
    selector: Selector,
    weight: u32,
    /// The regular expression, and whether it has to match.
    pub filter: Option<(EcmaRegex, bool)>,
    modifiers: Modifiers,
    pub types: Option<Vec<TypeModifier>>,
    pub leading_underscore: Option<Underscore>,
    pub trailing_underscore: Option<Underscore>,
    pub prefix: Vec<String>,
    pub suffix: Vec<String>,
    /// Text of the regular expression, itself, and whether it has to match.
    pub custom: Option<(String, EcmaRegex, bool)>,
    pub format: Vec<Format>,
}

impl Rule {
    /// Whether the name is declared in the ways that the options ask for.
    pub fn fits(&self, modifiers: Modifiers) -> bool {
        modifiers.has_all(self.modifiers)
    }

    pub fn needs_unused(&self) -> bool {
        self.modifiers.has(Modifier::Unused)
    }
}

/// `normalizeOption`.
///
/// # Errors
/// Returns the reason if ESLint would refuse the options.
pub fn normalize(convention: &Convention) -> Result<Vec<Rule>, String> {
    let (selectors, is_list) = match &convention.selector {
        Selectors::One(selector) => (std::slice::from_ref(selector), false),
        Selectors::Many(selectors) => (&selectors[..], true),
    };
    // The schema has no such limits for a list of selectors
    if !is_list && let [selector] = selectors {
        let allowed = selector.allowed_modifiers();
        if let Some(modifier) = convention.modifiers.iter().find(|it| !allowed.contains(it)) {
            return Err(format!("`{selector:?}` cannot have the modifier `{modifier:?}`"));
        }
        let can_have_types = selector.can_have_types()
            || matches!(selector, Selector::Property | Selector::AutoAccessor | Selector::Accessor);
        if convention.types.is_some() && !can_have_types {
            return Err(format!("`{selector:?}` cannot have `types`"));
        }
    }
    if convention.prefix.iter().chain(&convention.suffix).any(String::is_empty) {
        return Err("`prefix` and `suffix` cannot have an empty text".to_string());
    }
    let filter = match &convention.filter {
        None => None,
        Some(Filter::Text(text)) if text.is_empty() => {
            return Err("`filter` cannot be an empty text".to_string());
        }
        Some(Filter::Text(text)) => Some((EcmaRegex::new(text, "u")?, true)),
        Some(Filter::Regex(it)) => Some((EcmaRegex::new(&it.regex, "u")?, it.r#match)),
    };
    let custom = match &convention.custom {
        None => None,
        Some(it) => {
            let text = crate::eslint_parity::utils::ecma_regex::regex_text(&it.regex);
            Some((format!("{text}u"), EcmaRegex::new(&it.regex, "u")?, it.r#match))
        }
    };
    let mut modifiers = Modifiers::default();
    for modifier in &convention.modifiers {
        modifiers.add(*modifier);
    }
    // Options with a filter come first, then those with types
    let mut weight = modifiers.0;
    for ty in convention.types.iter().flatten() {
        weight |= 1 << (17 + *ty as u32);
    }
    if filter.is_some() {
        weight |= 1 << 30;
    }
    let rule = |selector: &Selector| Rule {
        selector: *selector,
        weight,
        filter: filter.clone(),
        modifiers,
        types: convention.types.clone(),
        leading_underscore: convention.leading_underscore,
        trailing_underscore: convention.trailing_underscore,
        prefix: convention.prefix.clone(),
        suffix: convention.suffix.clone(),
        custom: custom.clone(),
        format: convention.format.clone().unwrap_or_default(),
    };
    Ok(selectors.iter().map(rule).collect())
}

/// Rules for one kind of name, the most precise one first. The first one that fits decides.
pub fn rules_for(selector: Selector, rules: &[Rule]) -> Vec<Rule> {
    let mut found: Vec<Rule> =
        rules.iter().filter(|rule| rule.selector.bits() & selector.bits() != 0).cloned().collect();
    found.sort_by_key(|rule| {
        let is_strong_group = matches!(rule.selector, Selector::Method | Selector::Property);
        (
            rule.selector.is_group(),
            !is_strong_group,
            Reverse(rule.selector.bits()),
            Reverse(rule.weight),
        )
    });
    found
}
