use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind, MemberExpressionKind,
    ast::{Expression, MemberExpression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::GetSpan;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        ast_utils::{static_member_name, static_string_value},
        estree_nodes::{is_argument, parent},
        js_text::js_text,
        scope_manager::ScopeManager,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoExtendNative(Box<NoExtendNativeConfig>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct NoExtendNativeConfig {
    /// Built-ins that may get new properties.
    exceptions: Vec<String>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows adding properties to the prototype of a built-in such as `Object`.
    ///
    /// ### Why is this bad?
    ///
    /// Every object of the program gets the property, which breaks code that does not expect it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// Object.prototype.extra = 55;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const extra = 55;
    /// ```
    NoExtendNative,
    eslint,
    suspicious,
    config = NoExtendNativeConfig,
    version = "1.100.0",
    short_description = "Disallow extending native types.",
);

/// The capitalized globals of the latest ECMAScript in `eslint/conf/globals.js`.
const BUILTINS: &[&str] = &[
    "AggregateError",
    "Array",
    "ArrayBuffer",
    "AsyncDisposableStack",
    "Atomics",
    "BigInt",
    "BigInt64Array",
    "BigUint64Array",
    "Boolean",
    "DataView",
    "Date",
    "DisposableStack",
    "Error",
    "EvalError",
    "FinalizationRegistry",
    "Float16Array",
    "Float32Array",
    "Float64Array",
    "Function",
    "Infinity",
    "Int16Array",
    "Int32Array",
    "Int8Array",
    "Intl",
    "Iterator",
    "JSON",
    "Map",
    "Math",
    "NaN",
    "Number",
    "Object",
    "Promise",
    "Proxy",
    "RangeError",
    "ReferenceError",
    "Reflect",
    "RegExp",
    "Set",
    "SharedArrayBuffer",
    "String",
    "SuppressedError",
    "Symbol",
    "SyntaxError",
    "Temporal",
    "TypeError",
    "URIError",
    "Uint16Array",
    "Uint32Array",
    "Uint8Array",
    "Uint8ClampedArray",
    "WeakMap",
    "WeakRef",
    "WeakSet",
];

impl Rule for NoExtendNative {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<NoExtendNativeConfig>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext) {
        // Both ways to extend need the word
        if !ctx.source_text().contains("prototype") && !ctx.source_text().contains('\\') {
            return;
        }
        let scopes = ctx.scope_manager();
        for name in BUILTINS {
            let Some(variable) = scopes.variable_in(ScopeManager::GLOBAL, name) else { continue };
            if self.0.exceptions.iter().any(|exception| exception == name) {
                continue;
            }
            for reference in &scopes.variables[variable].references {
                check(scopes.references[*reference].identifier.node, name, ctx);
            }
        }
    }
}

/// Reports `Object.prototype.a = 1` and `Object.defineProperty(Object.prototype, "a", {})`, where
/// `id` is the `Object` in front of `.prototype`.
fn check(id: NodeId, builtin: &str, ctx: &LintContext) {
    let nodes = ctx.nodes();
    let access = parent(id, ctx);
    let Some(member) = access.kind().as_member_expression_kind() else { return };
    let name = match member {
        MemberExpressionKind::Computed(member) => static_string_value(&member.expression),
        _ => member.static_property_name().map(|name| js_text(name).into_owned()),
    };
    if member.object().without_parentheses().node_id() != id
        || name.is_none_or(|n| n != "prototype")
    {
        return;
    }
    // `(Object?.prototype)` is a chain of its own
    let mut prototype = access;
    let around = parent(prototype.id(), ctx);
    if matches!(around.kind(), AstKind::ChainExpression(_)) {
        prototype = around;
    }

    let span = prototype.span();
    let around = parent(prototype.id(), ctx);
    let extension = match around.kind() {
        // `*.prototype.a = 1`
        kind if kind
            .as_member_expression_kind()
            .is_some_and(|member| member.object().without_parentheses().span() == span) =>
        {
            let assignment = parent(around.id(), ctx);
            match assignment.kind() {
                AstKind::AssignmentExpression(expression)
                    if expression.left.span() == around.span() =>
                {
                    Some(assignment)
                }
                _ => None,
            }
        }
        // `Object.defineProperty(*.prototype, ...)`
        AstKind::CallExpression(call)
            if call.arguments.first().is_some_and(|first| is_argument(first, prototype.id()))
                && is_define_property(&call.callee) =>
        {
            Some(around)
        }
        _ => None,
    };
    if let Some(node) = extension {
        ctx.diagnostic(
            OxcDiagnostic::warn(format!(
                "{builtin} prototype is read only, properties should not be added."
            ))
            .with_label(nodes.get_node(node.id()).span()),
        );
    }
}

/// `Object.defineProperty` or `Object.defineProperties`, however the member is written.
fn is_define_property(callee: &Expression) -> bool {
    let callee = callee.without_parentheses();
    let member: Option<&MemberExpression> = match callee {
        Expression::ChainExpression(chain) => chain.expression.as_member_expression(),
        _ => callee.as_member_expression(),
    };
    member.is_some_and(|member| {
        matches!(
            member.object().without_parentheses(),
            Expression::Identifier(object) if object.name == "Object"
        ) && static_member_name(member)
            .is_some_and(|name| name == "defineProperty" || name == "defineProperties")
    })
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoExtendNative>();
}
