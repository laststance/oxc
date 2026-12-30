use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ast_utils::is_default_this_binding,
        estree_nodes::{is_function, is_module},
        scope_manager::{has_strict_mode, language_option},
    },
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

/// Whether the code of a function or of the file runs in strict mode.
fn is_strict<'a>(kind: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
    let scope = match kind {
        AstKind::Function(function) => function.scope_id(),
        AstKind::Program(program) => program.scope_id(),
        _ => return true,
    };
    has_strict_mode(ctx) && (is_module(ctx) || ctx.scoping().scope_flags(scope).is_strict_mode())
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `this` where it is `undefined`.
    ///
    /// ### Why is this bad?
    ///
    /// In strict mode, `this` is `undefined` in a function that is no method and no constructor.
    /// Reading a property of it throws a `TypeError`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// "use strict";
    ///
    /// function foo() {
    ///   this.a = 0;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// "use strict";
    ///
    /// function Foo() {
    ///   this.a = 0;
    /// }
    ///
    /// class Bar {
    ///   constructor() {
    ///     this.a = 0;
    ///   }
    /// }
    /// ```
    NoInvalidThis,
    eslint,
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
        // `this` in `<this.component />` is a `JSXIdentifier` in ESTree
        if matches!(
            ctx.nodes().parent_kind(node.id()),
            AstKind::JSXMemberExpression(_)
                | AstKind::JSXOpeningElement(_)
                | AstKind::JSXClosingElement(_)
        ) {
            return;
        }
        // Find the code that `this` belongs to. Arrow functions take it from the code around them.
        let mut child = node.id();
        for around in ctx.nodes().ancestors(node.id()) {
            let is_valid = match around.kind() {
                AstKind::StaticBlock(_) => true,
                // The value of a field runs like a method, the key like the code around the class
                AstKind::PropertyDefinition(property)
                    if property.value.as_ref().is_some_and(|value| value.node_id() == child) =>
                {
                    true
                }
                AstKind::AccessorProperty(property)
                    if property.value.as_ref().is_some_and(|value| value.node_id() == child) =>
                {
                    true
                }
                AstKind::Program(_) => {
                    // The top of a CommonJS file is a function too, but the original only knows that
                    // from `globalReturn` and not from `sourceType`
                    let has_global_return =
                        language_option(ctx, "/parserOptions/ecmaFeatures/globalReturn")
                            .is_some_and(|value| value == true);
                    !(is_module(ctx) || (has_global_return && is_strict(around.kind(), ctx)))
                }
                kind if is_function(kind)
                    && !matches!(kind, AstKind::ArrowFunctionExpression(_)) =>
                {
                    !is_strict(kind, ctx)
                        || !is_default_this_binding(around, ctx, self.cap_is_constructor)
                }
                _ => {
                    child = around.id();
                    continue;
                }
            };
            if !is_valid {
                ctx.diagnostic(OxcDiagnostic::warn("Unexpected 'this'.").with_label(this.span));
            }
            return;
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoInvalidThis>();
}
