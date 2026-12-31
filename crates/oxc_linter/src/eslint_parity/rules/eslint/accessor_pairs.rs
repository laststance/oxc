use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{ObjectExpression, ObjectMethodKind, ObjectPropertyKind},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        accessors::{Accessors, accessor_name, accessors_of},
        ast_utils::{function_head_span, get_static_property_name, is_property_descriptor},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct AccessorPairs(Box<Config>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Reports a getter without a setter.
    get_without_set: bool,
    /// Reports a setter without a getter.
    set_without_get: bool,
    /// Also checks classes.
    enforce_for_class_members: bool,
    /// Also checks interfaces and type literals.
    #[serde(rename = "enforceForTSTypes")]
    enforce_for_ts_types: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            get_without_set: false,
            set_without_get: true,
            enforce_for_class_members: true,
            enforce_for_ts_types: false,
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a getter for every setter of an object or a class, and on request the reverse.
    ///
    /// ### Why is this bad?
    ///
    /// A property with only a setter reads as `undefined`, which is rarely what the author meant.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// var o = {
    ///   set a(value) {
    ///     this.value = value;
    ///   },
    /// };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// var o = {
    ///   set a(value) {
    ///     this.value = value;
    ///   },
    ///   get a() {
    ///     return this.value;
    ///   },
    /// };
    /// ```
    AccessorPairs,
    eslint,
    pedantic,
    tokens,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce getter and setter pairs in objects and classes.",
);

/// Reports the accessors of an object, a class or a type that have no partner.
///
/// @param `place` - What the message says before the name of the function.
fn check_accessors<'a>(node: &AstNode<'a>, place: &str, config: &Config, ctx: &LintContext<'a>) {
    for Accessors { getters, setters } in accessors_of(node, ctx) {
        let (lonely, missing) = match (getters.is_empty(), setters.is_empty()) {
            (true, false) if config.set_without_get => (setters, "Getter"),
            (false, true) if config.get_without_set => (getters, "Setter"),
            _ => continue,
        };
        for (_, node) in lonely {
            let node = ctx.nodes().get_node(node);
            let name = accessor_name(node, ctx);
            ctx.diagnostic(
                OxcDiagnostic::warn(format!("{missing} is not present for {place}{name}."))
                    .with_label(function_head_span(node, ctx)),
            );
        }
    }
}

/// Reports a descriptor that has `set` without `get`, or the reverse.
fn check_descriptor<'a>(
    node: &AstNode<'a>,
    object: &ObjectExpression<'a>,
    config: &Config,
    ctx: &LintContext<'a>,
) {
    let has = |wanted: &str| {
        object.properties.iter().any(|property| {
            let key = match property {
                ObjectPropertyKind::ObjectProperty(property) => &property.key,
                ObjectPropertyKind::MethodProperty(method)
                    if method.kind == ObjectMethodKind::Method =>
                {
                    &method.key
                }
                _ => return false,
            };
            get_static_property_name(key).is_some_and(|name| name == wanted)
        })
    };
    let (has_get, has_set) = (has("get"), has("set"));
    let is_missing_get = config.set_without_get && has_set && !has_get;
    let is_missing_set = config.get_without_set && has_get && !has_set;
    if !(is_missing_get || is_missing_set) || !is_property_descriptor(node, ctx) {
        return;
    }
    let missing = if is_missing_get { "Getter" } else { "Setter" };
    ctx.diagnostic(
        OxcDiagnostic::warn(format!("{missing} is not present in property descriptor."))
            .with_label(object.span),
    );
}

impl Rule for AccessorPairs {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let config = &*self.0;
        if !config.get_without_set && !config.set_without_get {
            return;
        }
        match node.kind() {
            AstKind::ObjectExpression(object) => {
                check_accessors(node, "", config, ctx);
                check_descriptor(node, object, config, ctx);
            }
            AstKind::ClassBody(_) if config.enforce_for_class_members => {
                check_accessors(node, "class ", config, ctx);
            }
            AstKind::TSTypeLiteral(_) | AstKind::TSInterfaceBody(_)
                if config.enforce_for_ts_types =>
            {
                check_accessors(node, "type ", config, ctx);
            }
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<AccessorPairs>();
}
