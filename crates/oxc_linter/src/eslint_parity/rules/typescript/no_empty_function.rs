use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{MethodDefinitionKind, TSAccessibility},
};
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{estree_nodes, typescript_extends::check_empty_function},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoEmptyFunction(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Kinds of functions that may be empty.
    allow: Vec<String>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows empty functions.
    ///
    /// ### Why is this bad?
    ///
    /// An empty function looks like code that someone forgot to write.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// function foo() {}
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// function foo() {
    ///   // nothing to do
    /// }
    /// ```
    NoEmptyFunction,
    typescript,
    restriction,
    tokens,
    suggestion,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow empty functions.",
);

impl Rule for NoEmptyFunction {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if !matches!(node.kind(), AstKind::ArrowFunctionExpression(_) | AstKind::Function(_))
            || self.is_allowed_method(node, ctx)
        {
            return;
        }
        check_empty_function(node, &self.0.allow, ctx);
    }
}

impl NoEmptyFunction {
    /// What the extension rule allows on top of the core rule, for methods only.
    fn is_allowed_method(&self, node: &AstNode, ctx: &LintContext) -> bool {
        let AstKind::Function(function) = node.kind() else { return false };
        let AstKind::MethodDefinition(method) = estree_nodes::parent(node.id(), ctx).kind() else {
            return false;
        };
        let is_empty = function
            .body
            .as_ref()
            .is_some_and(|body| body.statements.is_empty() && body.directives.is_empty());
        if !is_empty {
            return false;
        }
        let is_allowed = |name: &str| self.0.allow.iter().any(|allowed| allowed == name);
        let is_allowed_constructor = method.kind == MethodDefinitionKind::Constructor
            && (method.accessibility == Some(TSAccessibility::Protected)
                && is_allowed("protected-constructors")
                || method.accessibility == Some(TSAccessibility::Private)
                    && is_allowed("private-constructors")
                || function.params.items.iter().any(|param| {
                    param.accessibility.is_some() || param.readonly || param.r#override
                }));
        is_allowed_constructor
            || is_allowed("decoratedFunctions") && !method.decorators.is_empty()
            || is_allowed("overrideMethods") && method.r#override
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoEmptyFunction>();
}
