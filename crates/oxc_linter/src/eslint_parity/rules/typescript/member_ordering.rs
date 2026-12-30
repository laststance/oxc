use std::{borrow::Cow, cmp::Ordering};

use cow_utils::CowUtils;
use rustc_hash::FxHashSet;
use schemars::{JsonSchema, r#gen::SchemaGenerator, schema::Schema};
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        AccessorPropertyType, ArrowFunctionExpression, ClassBody, ClassElement, ClassType,
        ComputedMemberExpression, Expression, Function, MethodDefinitionKind, MethodDefinitionType,
        PrivateFieldExpression, PropertyDefinitionType, PropertyKey, StaticMemberExpression,
        TSAccessibility, TSMethodSignatureKind, TSSignature,
    },
};
use oxc_ast_visit::Visit;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::ScopeFlags;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        collation::compare_code_units,
        estree_nodes::is_optional_accessor,
        member_names::{literal_value, member_name},
        natural_compare::natural_compare,
    },
    rule::{DefaultRuleConfig, Rule},
};

/// The kinds of member types in the order that the original ranks them by default.
const DEFAULT_ORDER: [&str; 117] = [
    "signature",
    "call-signature",
    "public-static-field",
    "protected-static-field",
    "private-static-field",
    "#private-static-field",
    "public-decorated-field",
    "protected-decorated-field",
    "private-decorated-field",
    "public-instance-field",
    "protected-instance-field",
    "private-instance-field",
    "#private-instance-field",
    "public-abstract-field",
    "protected-abstract-field",
    "public-field",
    "protected-field",
    "private-field",
    "#private-field",
    "static-field",
    "instance-field",
    "abstract-field",
    "decorated-field",
    "field",
    "static-initialization",
    "public-constructor",
    "protected-constructor",
    "private-constructor",
    "constructor",
    "public-static-accessor",
    "protected-static-accessor",
    "private-static-accessor",
    "#private-static-accessor",
    "public-decorated-accessor",
    "protected-decorated-accessor",
    "private-decorated-accessor",
    "public-instance-accessor",
    "protected-instance-accessor",
    "private-instance-accessor",
    "#private-instance-accessor",
    "public-abstract-accessor",
    "protected-abstract-accessor",
    "public-accessor",
    "protected-accessor",
    "private-accessor",
    "#private-accessor",
    "static-accessor",
    "instance-accessor",
    "abstract-accessor",
    "decorated-accessor",
    "accessor",
    "public-static-get",
    "protected-static-get",
    "private-static-get",
    "#private-static-get",
    "public-decorated-get",
    "protected-decorated-get",
    "private-decorated-get",
    "public-instance-get",
    "protected-instance-get",
    "private-instance-get",
    "#private-instance-get",
    "public-abstract-get",
    "protected-abstract-get",
    "public-get",
    "protected-get",
    "private-get",
    "#private-get",
    "static-get",
    "instance-get",
    "abstract-get",
    "decorated-get",
    "get",
    "public-static-set",
    "protected-static-set",
    "private-static-set",
    "#private-static-set",
    "public-decorated-set",
    "protected-decorated-set",
    "private-decorated-set",
    "public-instance-set",
    "protected-instance-set",
    "private-instance-set",
    "#private-instance-set",
    "public-abstract-set",
    "protected-abstract-set",
    "public-set",
    "protected-set",
    "private-set",
    "#private-set",
    "static-set",
    "instance-set",
    "abstract-set",
    "decorated-set",
    "set",
    "public-static-method",
    "protected-static-method",
    "private-static-method",
    "#private-static-method",
    "public-decorated-method",
    "protected-decorated-method",
    "private-decorated-method",
    "public-instance-method",
    "protected-instance-method",
    "private-instance-method",
    "#private-instance-method",
    "public-abstract-method",
    "protected-abstract-method",
    "public-method",
    "protected-method",
    "private-method",
    "#private-method",
    "static-method",
    "instance-method",
    "abstract-method",
    "decorated-method",
    "method",
];

#[derive(Debug, Default, Clone)]
pub struct MemberOrdering(Box<Config>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Signature,
    ReadonlySignature,
    CallSignature,
    Field,
    ReadonlyField,
    Method,
    Constructor,
    Accessor,
    Get,
    Set,
    StaticInitialization,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Visibility {
    Public,
    Protected,
    Private,
    HashPrivate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Modifier {
    Static,
    Instance,
    Abstract,
    Decorated,
}

/// A member type such as `public-static-field`, split into its parts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MemberType {
    visibility: Option<Visibility>,
    modifier: Option<Modifier>,
    kind: Kind,
}

impl MemberType {
    fn parse(name: &str) -> Option<Self> {
        let mut rest = name;
        let visibility = [
            ("public-", Visibility::Public),
            ("protected-", Visibility::Protected),
            ("private-", Visibility::Private),
            ("#private-", Visibility::HashPrivate),
        ]
        .into_iter()
        .find_map(|(prefix, visibility)| {
            rest.strip_prefix(prefix).map(|after| {
                rest = after;
                visibility
            })
        });
        // `static-initialization` is a kind of its own, not a static `initialization`
        let is_static_initialization = rest == "static-initialization";
        let modifier = [
            ("static-", Modifier::Static),
            ("instance-", Modifier::Instance),
            ("abstract-", Modifier::Abstract),
            ("decorated-", Modifier::Decorated),
        ]
        .into_iter()
        .filter(|_| !is_static_initialization)
        .find_map(|(prefix, modifier)| {
            rest.strip_prefix(prefix).map(|after| {
                rest = after;
                modifier
            })
        });
        let kind = match rest {
            "signature" => Kind::Signature,
            "readonly-signature" => Kind::ReadonlySignature,
            "call-signature" => Kind::CallSignature,
            "field" => Kind::Field,
            "readonly-field" => Kind::ReadonlyField,
            "method" => Kind::Method,
            "constructor" => Kind::Constructor,
            "accessor" => Kind::Accessor,
            "get" => Kind::Get,
            "set" => Kind::Set,
            "static-initialization" => Kind::StaticInitialization,
            _ => return None,
        };
        Some(Self { visibility, modifier, kind })
    }
}

/// A member type as the config spells it, which messages repeat.
#[derive(Debug, Clone, Deserialize)]
#[serde(try_from = "String")]
struct MemberTypeName {
    name: String,
    member_type: MemberType,
}

impl TryFrom<String> for MemberTypeName {
    type Error = String;

    fn try_from(name: String) -> Result<Self, Self::Error> {
        match MemberType::parse(&name) {
            Some(member_type) => Ok(Self { name, member_type }),
            None => Err(format!("unknown member type `{name}`")),
        }
    }
}

impl JsonSchema for MemberTypeName {
    fn schema_name() -> String {
        String::schema_name()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        String::json_schema(generator)
    }
}

/// One rank of an order: a member type, or several that may mix.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
enum Rank {
    One(MemberTypeName),
    Many(Vec<MemberTypeName>),
}

impl Rank {
    fn names(&self) -> &[MemberTypeName] {
        match self {
            Self::One(name) => std::slice::from_ref(name),
            Self::Many(names) => names,
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Never {
    Never,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
enum MemberTypes {
    Never(Never),
    List(Vec<Rank>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum Order {
    Alphabetically,
    AlphabeticallyCaseInsensitive,
    AsWritten,
    Natural,
    NaturalCaseInsensitive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum OptionalityOrder {
    OptionalFirst,
    RequiredFirst,
}

#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct ObjectOrder {
    member_types: Option<MemberTypes>,
    optionality_order: Option<OptionalityOrder>,
    order: Option<Order>,
}

/// How to order the members of one kind of container.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
enum OrderConfig {
    Never(Never),
    List(Vec<Rank>),
    Object(ObjectOrder),
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Which ordering to enforce for classes.
    classes: Option<OrderConfig>,
    /// Which ordering to enforce for classExpressions.
    class_expressions: Option<OrderConfig>,
    /// Which ordering to enforce for default.
    default: OrderConfig,
    /// Which ordering to enforce for interfaces.
    interfaces: Option<OrderConfig>,
    /// Which ordering to enforce for typeLiterals.
    type_literals: Option<OrderConfig>,
}

fn default_member_types() -> Vec<Rank> {
    DEFAULT_ORDER
        .iter()
        .filter_map(|&name| MemberTypeName::try_from(name.to_string()).ok().map(Rank::One))
        .collect()
}

impl Default for Config {
    fn default() -> Self {
        Self {
            classes: None,
            class_expressions: None,
            default: OrderConfig::Object(ObjectOrder {
                member_types: Some(MemberTypes::List(default_member_types())),
                ..ObjectOrder::default()
            }),
            interfaces: None,
            type_literals: None,
        }
    }
}

/// A member of a class, an interface or a type literal.
#[derive(Clone, Copy)]
enum Member<'a, 'b> {
    Class(&'b ClassElement<'a>),
    Signature(&'b TSSignature<'a>),
}

impl<'a, 'b> Member<'a, 'b> {
    fn span(self) -> Span {
        match self {
            Self::Class(element) => element.span(),
            Self::Signature(signature) => signature.span(),
        }
    }

    fn key(self) -> Option<&'b PropertyKey<'a>> {
        match self {
            Self::Class(ClassElement::MethodDefinition(method)) => Some(&method.key),
            Self::Class(ClassElement::PropertyDefinition(property)) => Some(&property.key),
            Self::Class(ClassElement::AccessorProperty(property)) => Some(&property.key),
            Self::Signature(TSSignature::TSPropertySignature(property)) => Some(&property.key),
            Self::Signature(TSSignature::TSMethodSignature(method)) => Some(&method.key),
            _ => None,
        }
    }

    /// Value of a field, whose reading of other members can force an order.
    fn initializer(self) -> Option<&'b Expression<'a>> {
        match self {
            Self::Class(ClassElement::PropertyDefinition(property)) => property.value.as_ref(),
            Self::Class(ClassElement::AccessorProperty(property)) => property.value.as_ref(),
            _ => None,
        }
    }

    fn is_optional(self, ctx: &LintContext) -> bool {
        match self {
            Self::Class(ClassElement::AccessorProperty(property)) => {
                is_optional_accessor(property, ctx)
            }
            Self::Class(ClassElement::MethodDefinition(method)) => method.optional,
            Self::Class(ClassElement::PropertyDefinition(property)) => property.optional,
            Self::Signature(TSSignature::TSPropertySignature(property)) => property.optional,
            Self::Signature(TSSignature::TSMethodSignature(method)) => method.optional,
            _ => false,
        }
    }

    fn kind(self) -> Kind {
        let field = |readonly: bool| if readonly { Kind::ReadonlyField } else { Kind::Field };
        match self {
            Self::Class(element) => match element {
                ClassElement::StaticBlock(_) => Kind::StaticInitialization,
                ClassElement::MethodDefinition(method) => match method.kind {
                    MethodDefinitionKind::Constructor => Kind::Constructor,
                    MethodDefinitionKind::Method => Kind::Method,
                    MethodDefinitionKind::Get => Kind::Get,
                    MethodDefinitionKind::Set => Kind::Set,
                },
                ClassElement::PropertyDefinition(property) => {
                    let is_function = property.r#type == PropertyDefinitionType::PropertyDefinition
                        && matches!(
                            property.value.as_ref().map(Expression::without_parentheses),
                            Some(
                                Expression::FunctionExpression(_)
                                    | Expression::ArrowFunctionExpression(_)
                            )
                        );
                    if is_function { Kind::Method } else { field(property.readonly) }
                }
                ClassElement::AccessorProperty(_) => Kind::Accessor,
                ClassElement::TSIndexSignature(signature) if signature.readonly => {
                    Kind::ReadonlySignature
                }
                ClassElement::TSIndexSignature(_) => Kind::Signature,
            },
            Self::Signature(signature) => match signature {
                TSSignature::TSMethodSignature(method) => match method.kind {
                    TSMethodSignatureKind::Method => Kind::Method,
                    TSMethodSignatureKind::Get => Kind::Get,
                    TSMethodSignatureKind::Set => Kind::Set,
                },
                TSSignature::TSCallSignatureDeclaration(_) => Kind::CallSignature,
                TSSignature::TSConstructSignatureDeclaration(_) => Kind::Constructor,
                TSSignature::TSPropertySignature(property) => field(property.readonly),
                TSSignature::TSIndexSignature(signature) if signature.readonly => {
                    Kind::ReadonlySignature
                }
                TSSignature::TSIndexSignature(_) => Kind::Signature,
            },
        }
    }

    /// Name in messages and for alphabetic order, or an empty string for a key that is empty.
    fn name(self, ctx: &LintContext<'a>) -> Cow<'a, str> {
        match self {
            Self::Class(ClassElement::StaticBlock(_)) => Cow::Borrowed("static block"),
            Self::Class(ClassElement::MethodDefinition(method))
                if method.kind == MethodDefinitionKind::Constructor =>
            {
                Cow::Borrowed("constructor")
            }
            Self::Class(ClassElement::TSIndexSignature(signature))
            | Self::Signature(TSSignature::TSIndexSignature(signature)) => {
                Cow::Borrowed(signature.parameter.name.as_str())
            }
            Self::Signature(TSSignature::TSConstructSignatureDeclaration(_)) => {
                Cow::Borrowed("new")
            }
            Self::Signature(TSSignature::TSCallSignatureDeclaration(_)) => Cow::Borrowed("call"),
            _ => self.key().map_or(Cow::Borrowed(""), |key| member_name(key, ctx).0),
        }
    }

    /// Place of this member in an order, or `None` for one that the order leaves alone.
    fn rank(self, ranks: &[Rank], supports_modifiers: bool) -> Option<usize> {
        // Overloads and other methods without a body have no place
        if let Self::Class(ClassElement::MethodDefinition(method)) = self
            && method.r#type == MethodDefinitionType::MethodDefinition
            && method.value.body.is_none()
        {
            return None;
        }
        let kind = self.kind();
        let position = |visibility, modifier, kind| {
            let wanted = MemberType { visibility, modifier, kind };
            ranks.iter().position(|rank| rank.names().iter().any(|name| name.member_type == wanted))
        };
        // The broader forms of a member type, tried from the most exact one on
        let mut found = None;
        if supports_modifiers {
            let (is_static, is_abstract, accessibility, is_decorated) = self.modifiers();
            let visibility = Some(match accessibility {
                Some(TSAccessibility::Protected) => Visibility::Protected,
                Some(TSAccessibility::Private) => Visibility::Private,
                None if matches!(self.key(), Some(PropertyKey::PrivateIdentifier(_))) => {
                    Visibility::HashPrivate
                }
                Some(TSAccessibility::Public) | None => Visibility::Public,
            });
            let scope = Some(if is_static {
                Modifier::Static
            } else if is_abstract {
                Modifier::Abstract
            } else {
                Modifier::Instance
            });
            let readonly = kind == Kind::ReadonlyField;
            if is_decorated
                && matches!(
                    kind,
                    Kind::ReadonlyField
                        | Kind::Field
                        | Kind::Method
                        | Kind::Accessor
                        | Kind::Get
                        | Kind::Set
                )
            {
                let decorated = Some(Modifier::Decorated);
                found = position(visibility, decorated, kind)
                    .or_else(|| position(None, decorated, kind));
                if readonly {
                    found = found
                        .or_else(|| position(visibility, decorated, Kind::Field))
                        .or_else(|| position(None, decorated, Kind::Field));
                }
            }
            if !matches!(
                kind,
                Kind::ReadonlySignature | Kind::Signature | Kind::StaticInitialization
            ) {
                // Constructors have no scope
                if kind != Kind::Constructor {
                    found = found
                        .or_else(|| position(visibility, scope, kind))
                        .or_else(|| position(None, scope, kind));
                    if readonly {
                        found = found
                            .or_else(|| position(visibility, scope, Kind::Field))
                            .or_else(|| position(None, scope, Kind::Field));
                    }
                }
                found = found.or_else(|| position(visibility, None, kind));
                if readonly {
                    found = found.or_else(|| position(visibility, None, Kind::Field));
                }
            }
        }
        found = found.or_else(|| position(None, None, kind));
        match kind {
            Kind::ReadonlySignature => found.or_else(|| position(None, None, Kind::Signature)),
            Kind::ReadonlyField => found.or_else(|| position(None, None, Kind::Field)),
            _ => found,
        }
    }

    /// Whether it is static, abstract, its accessibility, and whether it has decorators.
    fn modifiers(self) -> (bool, bool, Option<TSAccessibility>, bool) {
        match self {
            Self::Class(ClassElement::MethodDefinition(method)) => (
                method.r#static,
                method.r#type == MethodDefinitionType::TSAbstractMethodDefinition,
                method.accessibility,
                !method.decorators.is_empty(),
            ),
            Self::Class(ClassElement::PropertyDefinition(property)) => (
                property.r#static,
                property.r#type == PropertyDefinitionType::TSAbstractPropertyDefinition,
                property.accessibility,
                !property.decorators.is_empty(),
            ),
            Self::Class(ClassElement::AccessorProperty(property)) => (
                property.r#static,
                property.r#type == AccessorPropertyType::TSAbstractAccessorProperty,
                property.accessibility,
                !property.decorators.is_empty(),
            ),
            _ => (false, false, None, false),
        }
    }
}

/// Collects the `this.name` that a field value reads right away, outside functions and classes.
#[derive(Default)]
struct ThisReads<'a> {
    names: FxHashSet<Cow<'a, str>>,
}

impl<'a> ThisReads<'a> {
    fn add(&mut self, object: &Expression<'a>, name: Cow<'a, str>) {
        if matches!(object.without_parentheses(), Expression::ThisExpression(_)) {
            self.names.insert(name);
        }
    }
}

impl<'a> Visit<'a> for ThisReads<'a> {
    fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}

    fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}

    fn visit_class_body(&mut self, _: &ClassBody<'a>) {}

    fn visit_static_member_expression(&mut self, member: &StaticMemberExpression<'a>) {
        self.add(&member.object, Cow::Borrowed(member.property.name.as_str()));
        self.visit_expression(&member.object);
    }

    fn visit_private_field_expression(&mut self, member: &PrivateFieldExpression<'a>) {
        self.add(&member.object, Cow::Borrowed(member.field.name.as_str()));
        self.visit_expression(&member.object);
    }

    fn visit_computed_member_expression(&mut self, member: &ComputedMemberExpression<'a>) {
        // Only a literal or a plain template names a property
        if let Some(name) = literal_value(member.expression.without_parentheses()) {
            self.add(&member.object, name);
        }
        self.visit_expression(&member.object);
        self.visit_expression(&member.expression);
    }
}

/// Whether an alphabetic or natural order wants `name` before `previous`.
fn is_out_of_order(name: &str, previous: &str, order: Order) -> bool {
    if name == previous {
        return false;
    }
    let natural = |a: &str, b: &str| {
        let (a, b): (Vec<u16>, Vec<u16>) = (a.encode_utf16().collect(), b.encode_utf16().collect());
        natural_compare(&a, &b) != Ordering::Greater
    };
    match order {
        Order::Alphabetically => compare_code_units(name, previous) == Ordering::Less,
        Order::AlphabeticallyCaseInsensitive => {
            compare_code_units(&name.cow_to_lowercase(), &previous.cow_to_lowercase())
                == Ordering::Less
        }
        Order::Natural => natural(name, previous),
        Order::NaturalCaseInsensitive => {
            natural(&name.cow_to_lowercase(), &previous.cow_to_lowercase())
        }
        Order::AsWritten => false,
    }
}

/// The settings of one container, after the shorthand forms are spelled out.
struct Settings<'c> {
    member_types: Option<&'c [Rank]>,
    order: Option<Order>,
    optionality_order: Option<OptionalityOrder>,
    supports_modifiers: bool,
}

impl<'c> Settings<'c> {
    /// Returns `None` for `"never"`.
    fn new(config: &'c OrderConfig, supports_modifiers: bool) -> Option<Self> {
        let (member_types, order, optionality_order) = match config {
            OrderConfig::Never(_) => return None,
            OrderConfig::List(ranks) => (Some(ranks.as_slice()), None, None),
            OrderConfig::Object(object) => {
                let ranks = match &object.member_types {
                    Some(MemberTypes::List(ranks)) => Some(ranks.as_slice()),
                    _ => None,
                };
                (ranks, object.order, object.optionality_order)
            }
        };
        let order = order.filter(|&order| order != Order::AsWritten);
        Some(Self { member_types, order, optionality_order, supports_modifiers })
    }

    /// Checks all members, after splitting optional from required ones if the settings ask so.
    fn validate<'a>(&self, members: &[Member<'a, '_>], ctx: &LintContext<'a>) {
        let Some(optionality_order) = self.optionality_order else {
            return self.check_order(members, members, ctx);
        };
        let switch = (1..members.len())
            .find(|&i| members[i].is_optional(ctx) != members[i - 1].is_optional(ctx));
        let Some(switch) = switch else { return self.check_order(members, members, ctx) };
        if !check_required_order(members, switch, optionality_order, ctx) {
            return;
        }
        self.check_order(&members[..switch], members, ctx);
        self.check_order(&members[switch..], members, ctx);
    }

    /// Checks the order of the groups and the names of one run of members.
    fn check_order<'a>(
        &self,
        set: &[Member<'a, '_>],
        all: &[Member<'a, '_>],
        ctx: &LintContext<'a>,
    ) {
        let Some(ranks) = self.member_types else {
            if let Some(order) = self.order {
                check_alpha_sort(set.iter().copied(), order, ctx);
            }
            return;
        };
        let Some(groups) = self.check_group_sort(set, ranks, ctx) else {
            // The original looks at all members again here, not only at this run
            if let Some(order) = self.order {
                for group in self.group_by_type(all, ranks) {
                    check_alpha_sort(group.into_iter(), order, ctx);
                }
            }
            return;
        };
        if let Some(order) = self.order {
            for group in groups {
                check_alpha_sort(group.into_iter(), order, ctx);
            }
        }
    }

    /// Reports members that come after a later group. Returns the groups if there is none.
    fn check_group_sort<'a, 'b>(
        &self,
        members: &[Member<'a, 'b>],
        ranks: &[Rank],
        ctx: &LintContext<'a>,
    ) -> Option<Vec<Vec<Member<'a, 'b>>>> {
        let mut seen: Vec<usize> = Vec::new();
        let mut groups: Vec<Vec<Member<'a, 'b>>> = Vec::new();
        let mut is_sorted = true;
        for &member in members {
            let Some(rank) = member.rank(ranks, self.supports_modifiers) else { continue };
            match seen.last() {
                Some(&last) if rank < last => {
                    // The smallest rank above this one that came before
                    let lowest =
                        seen.iter().fold(
                            last,
                            |lowest, &seen| {
                                if seen > rank { lowest.min(seen) } else { lowest }
                            },
                        );
                    let names = ranks[lowest]
                        .names()
                        .iter()
                        .map(|name| name.name.cow_replace('-', " "))
                        .collect::<Vec<_>>()
                        .join(", ");
                    let name = member.name(ctx);
                    ctx.diagnostic(
                        OxcDiagnostic::warn(format!(
                            "Member {name} should be declared before all {names} definitions."
                        ))
                        .with_label(member.span()),
                    );
                    is_sorted = false;
                }
                Some(&last) if rank == last => {
                    if let Some(group) = groups.last_mut() {
                        group.push(member);
                    }
                }
                _ => {
                    seen.push(rank);
                    groups.push(vec![member]);
                }
            }
        }
        is_sorted.then_some(groups)
    }

    /// Runs of neighbors that share a rank. The last member never joins one, as in the original.
    fn group_by_type<'a, 'b>(
        &self,
        members: &[Member<'a, 'b>],
        ranks: &[Rank],
    ) -> Vec<Vec<Member<'a, 'b>>> {
        let found: Vec<_> =
            members.iter().map(|member| member.rank(ranks, self.supports_modifiers)).collect();
        let mut groups: Vec<Vec<Member<'a, 'b>>> = Vec::new();
        let mut previous = None;
        for index in 0..members.len().saturating_sub(1) {
            let (current, next) = (found[index], found[index + 1]);
            if previous == Some(current) {
                if let Some(group) = groups.last_mut() {
                    group.push(members[index]);
                }
            } else if current == next {
                groups.push(vec![members[index]]);
                previous = Some(current);
            }
        }
        groups
    }
}

/// Reports names that are out of order, unless a field value needs an earlier member.
fn check_alpha_sort<'a, 'b>(
    members: impl Iterator<Item = Member<'a, 'b>>,
    order: Order,
    ctx: &LintContext<'a>,
) where
    'a: 'b,
{
    // Members since the last one with a name, which a field value may read
    let mut since_previous: Vec<Member<'a, 'b>> = Vec::new();
    let mut previous = Cow::Borrowed("");
    for member in members {
        let name = member.name(ctx);
        if !name.is_empty() {
            if is_out_of_order(&name, &previous, order) {
                if is_blocked_by_earlier_members(member, &since_previous, ctx) {
                    since_previous.push(member);
                    continue;
                }
                ctx.diagnostic(
                    OxcDiagnostic::warn(format!(
                        "Member {name} should be declared before member {previous}."
                    ))
                    .with_label(member.span()),
                );
            }
            previous = name;
            since_previous.clear();
        }
        since_previous.push(member);
    }
}

/// Whether the value of a field reads one of the earlier members, so it cannot move above them.
fn is_blocked_by_earlier_members<'a>(
    member: Member<'a, '_>,
    earlier: &[Member<'a, '_>],
    ctx: &LintContext<'a>,
) -> bool {
    let Some(initializer) = member.initializer() else { return false };
    let mut reads = ThisReads::default();
    reads.visit_expression(initializer);
    !reads.names.is_empty()
        && earlier
            .iter()
            .any(|other| other.initializer().is_some() && reads.names.contains(&other.name(ctx)))
}

/// Reports the first member that breaks the split between optional and required members.
///
/// @param `switch` - Index of the first member whose optionality differs from the one before it.
fn check_required_order<'a>(
    members: &[Member<'a, '_>],
    switch: usize,
    order: OptionalityOrder,
    ctx: &LintContext<'a>,
) -> bool {
    let report = |member: Member<'a, '_>| {
        let kind = match order {
            OptionalityOrder::RequiredFirst => "required",
            OptionalityOrder::OptionalFirst => "optional",
        };
        let name = member.name(ctx);
        ctx.diagnostic(
            OxcDiagnostic::warn(format!(
                "Member {name} should be declared after all {kind} members."
            ))
            .with_label(member.span()),
        );
    };
    if members[0].is_optional(ctx) != (order == OptionalityOrder::OptionalFirst) {
        report(members[0]);
        return false;
    }
    if members[switch + 1..]
        .iter()
        .any(|member| member.is_optional(ctx) != members[switch].is_optional(ctx))
    {
        report(members[switch]);
        return false;
    }
    true
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires the members of classes, interfaces and type literals to follow a set order.
    ///
    /// ### Why is this bad?
    ///
    /// Members in a known order are easier to find.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// class Foo {
    ///   constructor() {}
    ///   static a = 1;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// class Foo {
    ///   static a = 1;
    ///   constructor() {}
    /// }
    /// ```
    MemberOrdering,
    typescript,
    style,
    config = Config,
    version = "1.100.0",
    short_description = "Require a consistent member declaration order.",
);

impl Rule for MemberOrdering {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let mut config = serde_json::from_value::<DefaultRuleConfig<Config>>(value)?.into_inner();
        // The defaults merge into an object, so it keeps the default member types
        if let OrderConfig::Object(object) = &mut config.default
            && object.member_types.is_none()
        {
            object.member_types = Some(MemberTypes::List(default_member_types()));
        }
        Ok(Self(Box::new(config)))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let config = &self.0;
        let (order, supports_modifiers) = match node.kind() {
            AstKind::Class(class) => {
                let own = if class.r#type == ClassType::ClassDeclaration {
                    &config.classes
                } else {
                    &config.class_expressions
                };
                (own, true)
            }
            AstKind::TSInterfaceDeclaration(_) => (&config.interfaces, false),
            AstKind::TSTypeLiteral(_) => (&config.type_literals, false),
            _ => return,
        };
        let order = order.as_ref().unwrap_or(&config.default);
        let Some(settings) = Settings::new(order, supports_modifiers) else { return };
        let members: Vec<Member<'a, '_>> = match node.kind() {
            AstKind::Class(class) => class.body.body.iter().map(Member::Class).collect(),
            AstKind::TSInterfaceDeclaration(interface) => {
                interface.body.body.iter().map(Member::Signature).collect()
            }
            AstKind::TSTypeLiteral(literal) => {
                literal.members.iter().map(Member::Signature).collect()
            }
            _ => return,
        };
        settings.validate(&members, ctx);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<MemberOrdering>();
}
