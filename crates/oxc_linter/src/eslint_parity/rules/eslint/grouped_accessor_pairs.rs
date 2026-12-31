use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        accessors::{Accessors, accessor_name, accessors_of},
        ast_utils::function_head_span,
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

/// Reports the pairs of an object, a class or a type that are apart, or in the wrong order.
fn check_accessors<'a>(node: &AstNode<'a>, order: Order, ctx: &LintContext<'a>) {
    for Accessors { getters, setters } in accessors_of(node, ctx) {
        let ([getter], [setter]) = (getters.as_slice(), setters.as_slice()) else { continue };
        let is_getter_first = getter.0 < setter.0;
        let (former, latter) = if is_getter_first { (getter, setter) } else { (setter, getter) };
        let is_apart = latter.0 - former.0 > 1;
        let is_wrong_order = match order {
            Order::Any => false,
            Order::GetBeforeSet => !is_getter_first,
            Order::SetBeforeGet => is_getter_first,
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

impl Rule for GroupedAccessorPairs {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if !matches!(
            node.kind(),
            AstKind::ObjectExpression(_)
                | AstKind::ClassBody(_)
                | AstKind::TSTypeLiteral(_)
                | AstKind::TSInterfaceBody(_)
        ) {
            return;
        }
        let Config(order, options) = &*self.0;
        let order = order.unwrap_or_default();
        let checks_types = options.as_ref().is_some_and(|options| options.enforce_for_ts_types);
        let is_checked = match node.kind() {
            AstKind::ObjectExpression(_) | AstKind::ClassBody(_) => true,
            AstKind::TSTypeLiteral(_) | AstKind::TSInterfaceBody(_) => checks_types,
            _ => false,
        };
        if is_checked {
            check_accessors(node, order, ctx);
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<GroupedAccessorPairs>();
}
