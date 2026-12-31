use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use std::{cmp::Ordering, collections::BTreeMap};

use rustc_hash::FxHashMap;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        ecma_regex::EcmaRegex,
        react::{Kind, Node},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct SortComp(Box<SortCompConfig>);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires one order for the methods of a component.
    ///
    /// By default static methods come first, then lifecycle methods, everything else, and `render`. The option `order` lists names, groups and regular expressions, and `groups` defines new groups.
    ///
    /// ### Why is this bad?
    ///
    /// Methods are easier to find if every component has them in the same order.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// class Hello extends React.Component {
    ///   render() {
    ///     return <div>Hello</div>;
    ///   }
    ///   componentDidMount() {}
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// class Hello extends React.Component {
    ///   componentDidMount() {}
    ///   render() {
    ///     return <div>Hello</div>;
    ///   }
    /// }
    /// ```
    SortComp,
    react,
    style,
    config = SortCompConfig,
    version = "1.100.0",
    short_description = "Require one order for the methods of a component.",
);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct SortCompConfig {
    /// Names, groups, and regular expressions such as `/^on.+$/`, in the wanted order.
    order: Option<Vec<String>>,
    /// Lists of names that `order` can use as one entry.
    groups: FxHashMap<String, Vec<String>>,
}

/// The group `lifecycle`, if the options do not define it.
const LIFECYCLE: [&str; 25] = [
    "displayName",
    "propTypes",
    "contextTypes",
    "childContextTypes",
    "mixins",
    "statics",
    "defaultProps",
    "constructor",
    "getDefaultProps",
    "state",
    "getInitialState",
    "getChildContext",
    "getDerivedStateFromProps",
    "componentWillMount",
    "UNSAFE_componentWillMount",
    "componentDidMount",
    "componentWillReceiveProps",
    "UNSAFE_componentWillReceiveProps",
    "shouldComponentUpdate",
    "componentWillUpdate",
    "UNSAFE_componentWillUpdate",
    "getSnapshotBeforeUpdate",
    "componentDidUpdate",
    "componentDidCatch",
    "componentWillUnmount",
];

/// One place in the wanted order.
enum Entry<'o> {
    Getters,
    Setters,
    TypeAnnotations,
    StaticVariables,
    StaticMethods,
    InstanceVariables,
    InstanceMethods,
    EverythingElse,
    Name(&'o str),
    Pattern(EcmaRegex),
}

impl<'o> Entry<'o> {
    fn new(text: &'o str) -> Self {
        match text {
            "getters" => Self::Getters,
            "setters" => Self::Setters,
            "type-annotations" => Self::TypeAnnotations,
            "static-variables" => Self::StaticVariables,
            "static-methods" => Self::StaticMethods,
            "instance-variables" => Self::InstanceVariables,
            "instance-methods" => Self::InstanceMethods,
            "everything-else" => Self::EverythingElse,
            _ => Self::pattern(text).unwrap_or(Self::Name(text)),
        }
    }

    /// Reads `/pattern/flags`, which can stand anywhere in the text.
    fn pattern(text: &str) -> Option<Self> {
        let (_, rest) = text.split_once('/')?;
        let (pattern, flags) = rest.rsplit_once('/')?;
        let end = flags.find(|flag| !"gimsuy".contains(flag)).unwrap_or(flags.len());
        let flags = &flags[..end];
        // With `y`, a match has to start at the first character
        let pattern =
            if flags.contains('y') { format!("^(?:{pattern})") } else { pattern.to_string() };
        let flags: String = flags.chars().filter(|flag| !matches!(flag, 'g' | 'y')).collect();
        EcmaRegex::new(&pattern, &flags).ok().map(Self::Pattern)
    }

    fn matches(&self, member: &Member) -> bool {
        let (is_static, is_field, is_function) =
            (member.is_static, member.is_field, member.is_function);
        match self {
            Self::Getters => member.kind == Some("get"),
            Self::Setters => member.kind == Some("set"),
            Self::TypeAnnotations => member.is_annotation,
            Self::StaticVariables => is_static && is_field && !is_function,
            Self::StaticMethods => is_static && is_function,
            Self::InstanceVariables => !is_static && is_field && !is_function,
            Self::InstanceMethods => !is_static && is_field && is_function,
            Self::EverythingElse => member.name == "everything-else",
            Self::Name(name) => member.name == *name,
            Self::Pattern(pattern) => pattern.is_match(member.name),
        }
    }
}

/// A member of a component, with what the groups ask about it.
struct Member<'c, 'a> {
    node: Node<'c, 'a>,
    name: &'c str,
    kind: Option<&'c str>,
    is_static: bool,
    is_field: bool,
    is_function: bool,
    /// Whether the field has a type and no value.
    is_annotation: bool,
    /// Places in the wanted order that fit the member.
    places: Vec<Place>,
}

/// Index in the wanted order. `NOWHERE` stands for the `Infinity` of the original.
type Place = usize;
const NOWHERE: Place = usize::MAX;

/// Members at one wrong place.
struct Misplaced<'c, 'a> {
    node: Node<'c, 'a>,
    name: &'c str,
    score: u32,
    /// The closest member that this one should change places with.
    distance: Option<Place>,
    other_name: &'c str,
    other_place: Place,
}

impl Rule for SortComp {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        DefaultRuleConfig::<Self>::from_value(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        if !ctx.may_have_components() {
            return;
        }
        let react = ctx.react();
        let components = react.components();
        if components.is_empty() {
            return;
        }
        let order = self.entries();
        // The original keeps one list for the whole file, so components can hide each other's errors
        let mut errors: BTreeMap<Place, Misplaced> = BTreeMap::new();
        for component in components {
            let members: Vec<Member> = react
                .node(component.node)
                .component_properties()
                .map(|node| Member::new(node, &order))
                .collect();
            for (index, member) in members.iter().enumerate() {
                for (other_index, other) in members.iter().enumerate() {
                    if let Some((place, other_place)) =
                        wrong_places(member, other, index.cmp(&other_index))
                    {
                        store_error(&mut errors, member, place, other, other_place);
                    }
                }
            }
        }
        remove_counterparts(&mut errors);
        for (place, error) in errors {
            let position = if place < error.other_place { "before" } else { "after" };
            ctx.diagnostic(
                OxcDiagnostic::warn(format!(
                    "{} should be placed {position} {}",
                    error.name, error.other_name
                ))
                .with_label(error.node.span()),
            );
        }
    }
}

impl SortComp {
    /// `getMethodsOrder`: the wanted order with all groups replaced by their names.
    fn entries(&self) -> Vec<Entry<'_>> {
        let default = ["static-methods", "lifecycle", "everything-else", "render"];
        let order: Vec<&str> = match &self.0.order {
            Some(order) => order.iter().map(String::as_str).collect(),
            None => default.to_vec(),
        };
        let mut entries = vec![];
        for entry in order {
            match self.0.groups.get(entry) {
                Some(names) => entries.extend(names.iter().map(|name| Entry::new(name))),
                None if entry == "lifecycle" => entries.extend(LIFECYCLE.map(Entry::Name)),
                None => entries.push(Entry::new(entry)),
            }
        }
        entries
    }
}

impl<'c, 'a> Member<'c, 'a> {
    fn new(node: Node<'c, 'a>, order: &[Entry]) -> Self {
        let kind = node.string("kind");
        let value = node.get("value");
        let is_field = node.is(Kind::PropertyDefinition);
        let has_function = value.is_some_and(|value| value.kind().is_function_like_expression());
        let mut member = Self {
            node,
            name: match kind {
                Some("get") => "getter functions",
                Some("set") => "setter functions",
                _ => node.key_name().unwrap_or("undefined"),
            },
            kind,
            is_static: node.is_true("static"),
            is_field,
            is_function: has_function && (is_field || node.is(Kind::MethodDefinition)),
            is_annotation: node.get("typeAnnotation").is_some()
                && node.has("value")
                && value.is_none(),
            places: vec![],
        };
        let places = order.iter().enumerate().filter(|(_, entry)| entry.matches(&member));
        member.places = places.map(|(place, _)| place).collect();
        if member.places.is_empty() {
            let rest = order.iter().position(|entry| matches!(entry, Entry::EverythingElse));
            member.places.push(rest.unwrap_or(NOWHERE));
        }
        member
    }
}

/// `comparePropsOrder`: the places of two members, unless one pair of places fits the order in
/// which the members stand.
fn wrong_places(member: &Member, other: &Member, order: Ordering) -> Option<(Place, Place)> {
    let fits = member.places.iter().any(|place| {
        other.places.iter().any(|other| [Ordering::Equal, order].contains(&place.cmp(other)))
    });
    if fits { None } else { Some((*member.places.last()?, *other.places.last()?)) }
}

/// `storeError`.
fn store_error<'c, 'a>(
    errors: &mut BTreeMap<Place, Misplaced<'c, 'a>>,
    member: &Member<'c, 'a>,
    place: Place,
    other: &Member<'c, 'a>,
    other_place: Place,
) {
    let error = errors.entry(place).or_insert_with(|| Misplaced {
        node: member.node,
        name: member.name,
        score: 0,
        distance: None,
        other_name: "",
        other_place: 0,
    });
    error.score += 1;
    // Another member at the same place only raises the score
    if error.name != member.name {
        return;
    }
    let is_infinite = place == NOWHERE || other_place == NOWHERE;
    let distance = if is_infinite { NOWHERE } else { place.abs_diff(other_place) };
    if error.distance.is_none_or(|known| distance <= known) {
        error.distance = Some(distance);
        error.other_name = other.name;
        error.other_place = other_place;
    }
}

/// `dedupeErrors`: keeps one of two errors that name each other, the one with the higher score.
fn remove_counterparts(errors: &mut BTreeMap<Place, Misplaced>) {
    let all: Vec<(Place, u32, Place)> =
        errors.iter().map(|(place, error)| (*place, error.score, error.other_place)).collect();
    for (place, score, other_place) in all {
        if let Some(other) = errors.get(&other_place) {
            let removed = if score > other.score { other_place } else { place };
            errors.remove(&removed);
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<SortComp>();
}
