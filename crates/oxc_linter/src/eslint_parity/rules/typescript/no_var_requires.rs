use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ecma_regex::EcmaRegex, estree_nodes, rule_options::deserialize_patterns,
        typescript::is_allowed_module,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoVarRequires(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
struct Config {
    /// Patterns of import paths that may be required.
    #[serde(deserialize_with = "deserialize_patterns")]
    #[schemars(with = "Vec<String>")]
    allow: Vec<EcmaRegex>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `require` calls whose result the code uses.
    ///
    /// ### Why is this bad?
    ///
    /// `import` gives TypeScript the types of the module, `require` gives `any`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// const foo = require('foo');
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// import foo from 'foo';
    /// require('foo');
    /// ```
    NoVarRequires,
    typescript,
    restriction,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow `require` statements except in import statements.",
);

impl Rule for NoVarRequires {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::CallExpression(call) = node.kind() else { return };
        if !matches!(call.callee.without_parentheses(), Expression::Identifier(id) if id.name == "require")
        {
            return;
        }
        if let Some(path) = call.arguments.first().and_then(|argument| argument.as_expression())
            && is_allowed_module(path.without_parentheses(), &self.0.allow)
        {
            return;
        }
        let mut parent = estree_nodes::parent(node.id(), ctx);
        if matches!(parent.kind(), AstKind::ChainExpression(_)) {
            parent = estree_nodes::parent(parent.id(), ctx);
        }
        if !matches!(
            parent.kind(),
            AstKind::CallExpression(_)
                | AstKind::StaticMemberExpression(_)
                | AstKind::ComputedMemberExpression(_)
                | AstKind::PrivateFieldExpression(_)
                | AstKind::NewExpression(_)
                | AstKind::TSAsExpression(_)
                | AstKind::TSTypeAssertion(_)
                | AstKind::VariableDeclarator(_)
        ) {
            return;
        }
        // A `require` that the code declares is some other function
        let manager = ctx.scope_manager();
        let is_declared = manager
            .variable_by_name(manager.scope_of(node.id(), ctx), "require")
            .is_some_and(|variable| !manager.variables[variable].identifiers.is_empty());
        if !is_declared {
            ctx.diagnostic(
                OxcDiagnostic::warn("Require statement not part of import statement.")
                    .with_label(call.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoVarRequires>();
}
