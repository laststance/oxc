use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{FunctionType, MethodDefinitionKind, ObjectMethodKind, TSAccessibility},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{ast_utils::get_function_name_with_kind, estree_nodes::parent},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoEmptyFunction(Box<NoEmptyFunctionConfig>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct NoEmptyFunctionConfig {
    /// Kinds of functions that may be empty.
    allow: Vec<Allow>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
enum Allow {
    Functions,
    ArrowFunctions,
    GeneratorFunctions,
    Methods,
    GeneratorMethods,
    Getters,
    Setters,
    Constructors,
    AsyncFunctions,
    AsyncMethods,
    PrivateConstructors,
    ProtectedConstructors,
    DecoratedFunctions,
    OverrideMethods,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows functions with an empty body and no comment in it.
    ///
    /// ### Why is this bad?
    ///
    /// An empty function is often code that was never written.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// function foo() {}
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// function foo() {
    ///   // nothing to do
    /// }
    /// ```
    NoEmptyFunction,
    eslint,
    restriction,
    tokens,
    suggestion,
    config = NoEmptyFunctionConfig,
    version = "1.100.0",
    short_description = "Disallow empty functions.",
);

impl NoEmptyFunction {
    /// Whether the options allow this function to be empty.
    fn is_allowed<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) -> bool {
        let allows = |kind: Allow| self.0.allow.contains(&kind);
        let AstKind::Function(function) = node.kind() else {
            return allows(Allow::ArrowFunctions);
        };
        let around = parent(node.id(), ctx).kind();
        // A kind of method that comes with its parent's decorators and `override`
        let method = |decorated: bool, overrides: bool| {
            (decorated && allows(Allow::DecoratedFunctions))
                || (overrides && allows(Allow::OverrideMethods))
        };
        let is_method = match around {
            AstKind::ObjectMethodProperty(property) => match property.kind {
                ObjectMethodKind::Get => return allows(Allow::Getters),
                ObjectMethodKind::Set => return allows(Allow::Setters),
                ObjectMethodKind::Method => true,
            },
            AstKind::MethodDefinition(definition) => {
                let decorated = !definition.decorators.is_empty();
                match definition.kind {
                    MethodDefinitionKind::Get => {
                        return allows(Allow::Getters) || method(decorated, definition.r#override);
                    }
                    MethodDefinitionKind::Set => {
                        return allows(Allow::Setters) || method(decorated, definition.r#override);
                    }
                    MethodDefinitionKind::Constructor => {
                        let accessibility = definition.accessibility;
                        return allows(Allow::Constructors)
                            || (accessibility == Some(TSAccessibility::Private)
                                && allows(Allow::PrivateConstructors))
                            || (accessibility == Some(TSAccessibility::Protected)
                                && allows(Allow::ProtectedConstructors))
                            // Parameter properties assign fields, so the body can be empty
                            || function.params.items.iter().any(|parameter| {
                                parameter.accessibility.is_some()
                                    || parameter.readonly
                                    || parameter.r#override
                            });
                    }
                    MethodDefinitionKind::Method => true,
                }
            }
            _ => false,
        };
        let kind = match (is_method, function.generator, function.r#async) {
            (false, false, false) => Allow::Functions,
            (false, true, _) => Allow::GeneratorFunctions,
            (false, false, true) => Allow::AsyncFunctions,
            (true, false, false) => Allow::Methods,
            (true, true, _) => Allow::GeneratorMethods,
            (true, false, true) => Allow::AsyncMethods,
        };
        allows(kind)
            || matches!(
                around,
                AstKind::MethodDefinition(definition)
                    if method(!definition.decorators.is_empty(), definition.r#override)
            )
    }
}

impl Rule for NoEmptyFunction {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<NoEmptyFunctionConfig>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let body = match node.kind() {
            AstKind::ArrowFunctionExpression(arrow) => {
                let Some(body) = arrow.body.as_function_body() else { return };
                body
            }
            AstKind::Function(function)
                if matches!(
                    function.r#type,
                    FunctionType::FunctionDeclaration | FunctionType::FunctionExpression
                ) =>
            {
                let Some(body) = &function.body else { return };
                body
            }
            _ => return,
        };
        // Oxc keeps `"use strict"` apart from the statements
        if !body.statements.is_empty()
            || !body.directives.is_empty()
            || ctx.source_code().comments_exist_between(body.span.start, body.span.end)
            || self.is_allowed(node, ctx)
        {
            return;
        }
        let name = get_function_name_with_kind(node, ctx);
        let inside = Span::new(body.span.start + 1, body.span.end - 1);
        ctx.diagnostic_with_suggestion(
            OxcDiagnostic::warn(format!("Unexpected empty {name}.")).with_label(body.span),
            |fixer| {
                fixer
                    .replace(inside, " /* empty */ ")
                    .with_message(format!("Add comment inside empty {name}."))
            },
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoEmptyFunction>();
}
