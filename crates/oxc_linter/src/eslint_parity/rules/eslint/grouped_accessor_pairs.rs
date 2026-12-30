use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        ClassElement, MethodDefinitionKind, MethodDefinitionType, ObjectMethodKind,
        ObjectPropertyKind, TSMethodSignatureKind, TSSignature,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::eslint_a::{
        AccessorKey, accessor_key, accessor_name, function_head_span,
    },
    rule::{Rule, TupleRuleConfig},
};

#[derive(Debug, Default, Clone)]
pub struct GroupedAccessorPairs(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
struct Config(Option<Order>, Option<Options>);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
enum Order {
    /// The two only have to be next to each other.
    #[default]
    #[serde(rename = "anyOrder")]
    Any,
    /// The getter comes first.
    GetBeforeSet,
    /// The setter comes first.
    SetBeforeGet,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct Options {
    /// Also checks interfaces and type literals.
    #[serde(rename = "enforceForTSTypes")]
    enforce_for_ts_types: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires the getter and the setter of a property to be next to each other.
    ///
    /// ### Why is this bad?
    ///
    /// Readers of one of the two look for the other one. It is easy to miss when other members sit
    /// between them.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// var o = {
    ///   get a() {
    ///     return this.value;
    ///   },
    ///   b: 1,
    ///   set a(value) {
    ///     this.value = value;
    ///   },
    /// };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// var o = {
    ///   get a() {
    ///     return this.value;
    ///   },
    ///   set a(value) {
    ///     this.value = value;
    ///   },
    ///   b: 1,
    /// };
    /// ```
    GroupedAccessorPairs,
    eslint,
    style,
    tokens,
    config = Config,
    version = "1.100.0",
    short_description = "Require grouped accessor pairs in object literals and classes.",
);

/// One getter or setter in a list of members.
struct Accessor<'a> {
    /// Place among all members of the list.
    index: usize,
    is_getter: bool,
    key: AccessorKey<'a>,
    /// The function, or the signature in a type.
    node: NodeId,
}

/// A key with its getters and setters, each with its place in the list.
type Group<'a> = (AccessorKey<'a>, Vec<(usize, NodeId)>, Vec<(usize, NodeId)>);

/// Reports the pairs of one list that are apart, or in the wrong order.
fn check_list<'a>(
    accessors: impl Iterator<Item = Accessor<'a>>,
    order: Order,
    ctx: &LintContext<'a>,
) {
    let mut groups: Vec<Group> = vec![];
    for accessor in accessors {
        let index = groups.iter().position(|group| group.0 == accessor.key).unwrap_or_else(|| {
            groups.push((accessor.key, vec![], vec![]));
            groups.len() - 1
        });
        let group = &mut groups[index];
        if accessor.is_getter { &mut group.1 } else { &mut group.2 }
            .push((accessor.index, accessor.node));
    }
    for (_, getters, setters) in groups {
        let ([getter], [setter]) = (getters.as_slice(), setters.as_slice()) else { continue };
        let (former, latter) =
            if getter.0 < setter.0 { (getter, setter) } else { (setter, getter) };
        let is_apart = latter.0 - former.0 > 1;
        let is_wrong_order = match order {
            Order::Any => false,
            Order::GetBeforeSet => getter.0 > setter.0,
            Order::SetBeforeGet => getter.0 < setter.0,
        };
        if !is_apart && !is_wrong_order {
            continue;
        }
        let former = ctx.nodes().get_node(former.1);
        let latter = ctx.nodes().get_node(latter.1);
        let former = accessor_name(former, ctx);
        let name = accessor_name(latter, ctx);
        let message = if is_apart {
            format!("Accessor pair {former} and {name} should be grouped.")
        } else {
            format!("Expected {name} to be before {former}.")
        };
        ctx.diagnostic(OxcDiagnostic::warn(message).with_label(function_head_span(latter, ctx)));
    }
}

/// Checks the signatures of an interface or a type literal, with `enforceForTSTypes`.
fn check_signatures<'a>(members: &[TSSignature<'a>], order: Order, ctx: &LintContext<'a>) {
    let accessors = members.iter().enumerate().filter_map(|(index, member)| {
        let TSSignature::TSMethodSignature(signature) = member else { return None };
        let is_getter = match signature.kind {
            TSMethodSignatureKind::Get => true,
            TSMethodSignatureKind::Set => false,
            TSMethodSignatureKind::Method => return None,
        };
        let node = signature.node_id();
        Some(Accessor { index, is_getter, key: accessor_key(&signature.key, ctx), node })
    });
    check_list(accessors, order, ctx);
}

impl Rule for GroupedAccessorPairs {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let Config(order, options) = &*self.0;
        let order = order.unwrap_or_default();
        let checks_types = options.as_ref().is_some_and(|options| options.enforce_for_ts_types);
        match node.kind() {
            AstKind::ObjectExpression(object) => {
                let accessors =
                    object.properties.iter().enumerate().filter_map(|(index, property)| {
                        let ObjectPropertyKind::MethodProperty(method) = property else {
                            return None;
                        };
                        let is_getter = match method.kind {
                            ObjectMethodKind::Get => true,
                            ObjectMethodKind::Set => false,
                            ObjectMethodKind::Method => return None,
                        };
                        let node = method.value.node_id();
                        let key = accessor_key(&method.key, ctx);
                        Some(Accessor { index, is_getter, key, node })
                    });
                check_list(accessors, order, ctx);
            }
            AstKind::ClassBody(body) => {
                for is_static in [false, true] {
                    let accessors = body.body.iter().enumerate().filter_map(|(index, element)| {
                        let ClassElement::MethodDefinition(method) = element else { return None };
                        if method.r#type != MethodDefinitionType::MethodDefinition
                            || method.r#static != is_static
                        {
                            return None;
                        }
                        let is_getter = match method.kind {
                            MethodDefinitionKind::Get => true,
                            MethodDefinitionKind::Set => false,
                            _ => return None,
                        };
                        let node = method.value.node_id();
                        let key = accessor_key(&method.key, ctx);
                        Some(Accessor { index, is_getter, key, node })
                    });
                    check_list(accessors, order, ctx);
                }
            }
            AstKind::TSTypeLiteral(literal) if checks_types => {
                check_signatures(&literal.members, order, ctx);
            }
            AstKind::TSInterfaceBody(body) if checks_types => {
                check_signatures(&body.body, order, ctx);
            }
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<GroupedAccessorPairs>();
}
