use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;
use oxc_syntax::operator::UnaryOperator;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::estree_nodes::{identifier_name, property_name},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct PreferReflect(Box<PreferReflectConfig>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct PreferReflectConfig {
    /// Methods that code may still use, for example `apply` or `delete`.
    exceptions: Vec<String>,
}

/// Finds the old name of a method, and the `Reflect` method that replaces it.
fn replacement(method: &str) -> Option<(&'static str, &'static str)> {
    Some(match method {
        "apply" => ("Function.prototype.apply", "Reflect.apply"),
        "call" => ("Function.prototype.call", "Reflect.apply"),
        "defineProperty" => ("Object.defineProperty", "Reflect.defineProperty"),
        "getOwnPropertyDescriptor" => {
            ("Object.getOwnPropertyDescriptor", "Reflect.getOwnPropertyDescriptor")
        }
        "getPrototypeOf" => ("Object.getPrototypeOf", "Reflect.getPrototypeOf"),
        "setPrototypeOf" => ("Object.setPrototypeOf", "Reflect.setPrototypeOf"),
        "isExtensible" => ("Object.isExtensible", "Reflect.isExtensible"),
        "getOwnPropertyNames" => ("Object.getOwnPropertyNames", "Reflect.getOwnPropertyNames"),
        "preventExtensions" => ("Object.preventExtensions", "Reflect.preventExtensions"),
        _ => return None,
    })
}

fn prefer_reflect(existing: &str, substitute: &str, span: Span) -> OxcDiagnostic {
    OxcDiagnostic::warn(format!("Avoid using {existing}, instead use {substitute}."))
        .with_label(span)
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires `Reflect` methods instead of older methods and the `delete` keyword.
    ///
    /// ### Why is this bad?
    ///
    /// ES2015 collects these operations in one object. ESLint now sees that as a bad reason to
    /// change working code and deprecated the rule.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// Object.defineProperty({}, "foo", { value: 1 });
    /// myFunction.call(obj, 1, 2);
    /// delete foo.bar;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// Reflect.defineProperty({}, "foo", { value: 1 });
    /// Reflect.apply(myFunction, obj, [1, 2]);
    /// Reflect.deleteProperty(foo, "bar");
    /// ```
    PreferReflect,
    eslint,
    restriction,
    config = PreferReflectConfig,
    version = "1.100.0",
    short_description = "Require `Reflect` methods where applicable.",
);

impl Rule for PreferReflect {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<PreferReflectConfig>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let is_exception = |name: &str| self.0.exceptions.iter().any(|exception| exception == name);
        match node.kind() {
            AstKind::CallExpression(call) => {
                let Some(member) = call.callee.without_parentheses().as_member_expression() else {
                    return;
                };
                if let Some(name) = property_name(member)
                    && let Some((existing, substitute)) = replacement(name)
                    && identifier_name(member.object()) != Some("Reflect")
                    && !is_exception(name)
                {
                    ctx.diagnostic(prefer_reflect(existing, substitute, call.span));
                }
            }
            // `delete foo` cannot be written with `Reflect`
            AstKind::UnaryExpression(unary)
                if unary.operator == UnaryOperator::Delete
                    && !matches!(
                        unary.argument.without_parentheses(),
                        Expression::Identifier(_)
                    )
                    && !is_exception("delete") =>
            {
                ctx.diagnostic(prefer_reflect(
                    "the delete keyword",
                    "Reflect.deleteProperty",
                    unary.span,
                ));
            }
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferReflect>();
}
