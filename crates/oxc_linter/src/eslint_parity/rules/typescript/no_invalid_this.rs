use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{AccessorPropertyType, FunctionType, PropertyDefinitionType},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::typescript_extends::is_valid_this,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct NoInvalidThis {
    /// Take a function whose name starts with a capital letter for a constructor.
    cap_is_constructor: bool,
}

impl Default for NoInvalidThis {
    fn default() -> Self {
        Self { cap_is_constructor: true }
    }
}

/// Whether a class field, and not a function, is the closest of the two around a node.
///
/// The original accepts `this` anywhere in such a field, in its key and decorators too.
fn is_in_class_field(node: &AstNode, ctx: &LintContext) -> bool {
    for kind in ctx.nodes().ancestor_kinds(node.id()) {
        match kind {
            // ESTree names the abstract ones apart, and the original does not list them
            AstKind::PropertyDefinition(property) => {
                if property.r#type == PropertyDefinitionType::PropertyDefinition {
                    return true;
                }
            }
            AstKind::AccessorProperty(property) => {
                if property.r#type == AccessorPropertyType::AccessorProperty {
                    return true;
                }
            }
            AstKind::Function(function)
                if matches!(
                    function.r#type,
                    FunctionType::FunctionDeclaration | FunctionType::FunctionExpression
                ) =>
            {
                return false;
            }
            _ => {}
        }
    }
    false
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `this` where it is `undefined`. Unlike the core rule, it knows `this` parameters
    /// and class fields.
    ///
    /// ### Why is this bad?
    ///
    /// In strict mode, `this` is `undefined` in a function that is no method and no constructor.
    /// Reading a property of it throws a `TypeError`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// function foo() {
    ///   this.a = 0;
    /// }
    /// export {};
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// function foo(this: Window) {
    ///   this.a = 0;
    /// }
    /// export {};
    /// ```
    NoInvalidThis,
    typescript,
    restriction,
    config = NoInvalidThis,
    version = "1.100.0",
    short_description =
        "Disallow use of `this` in contexts where the value of `this` is `undefined`.",
);

impl Rule for NoInvalidThis {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::ThisExpression(this) = node.kind() else { return };
        // A `this` parameter is part of the core check already
        if !is_in_class_field(node, ctx) && !is_valid_this(node, ctx, self.cap_is_constructor) {
            ctx.diagnostic(OxcDiagnostic::warn("Unexpected 'this'.").with_label(this.span));
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoInvalidThis>();
}
