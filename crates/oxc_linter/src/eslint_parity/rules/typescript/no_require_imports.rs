use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ecma_regex::EcmaRegex, js_text::js_text, rule_options::deserialize_patterns,
        typescript::is_allowed_module,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoRequireImports(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
struct Config {
    /// Patterns of import paths that may be required.
    #[serde(deserialize_with = "deserialize_patterns")]
    #[schemars(with = "Vec<String>")]
    allow: Vec<EcmaRegex>,
    /// Whether to allow `import x = require('foo')`.
    allow_as_import: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `require` calls and `import x = require()`.
    ///
    /// ### Why is this bad?
    ///
    /// ES module `import` is the form every tool reads.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// const lib = require('lib');
    /// import other = require('other');
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// import * as lib from 'lib';
    /// ```
    NoRequireImports,
    typescript,
    restriction,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow invocation of `require()`.",
);

impl Rule for NoRequireImports {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::CallExpression(call) => {
                if !matches!(call.callee.without_parentheses(), Expression::Identifier(id) if id.name == "require")
                {
                    return;
                }
                if let Some(path) =
                    call.arguments.first().and_then(|argument| argument.as_expression())
                    && is_allowed_module(path.without_parentheses(), &self.0.allow)
                {
                    return;
                }
                // A `require` that the code declares is some other function
                let manager = ctx.scope_manager();
                let is_declared = manager
                    .variable_by_name(manager.scope_of(node.id(), ctx), "require")
                    .is_some_and(|variable| !manager.variables[variable].identifiers.is_empty());
                if !is_declared {
                    report(ctx, call.span);
                }
            }
            AstKind::TSExternalModuleReference(reference) => {
                let path = &reference.expression;
                if self.0.allow_as_import
                    && matches!(
                        ctx.nodes().parent_kind(node.id()),
                        AstKind::TSImportEqualsDeclaration(_)
                    )
                {
                    return;
                }
                if !self
                    .0
                    .allow
                    .iter()
                    .any(|pattern| pattern.is_match(&js_text(path.value).into_owned()))
                {
                    report(ctx, reference.span);
                }
            }
            _ => {}
        }
    }
}

fn report(ctx: &LintContext, span: Span) {
    ctx.diagnostic(
        OxcDiagnostic::warn("A `require()` style import is forbidden.").with_label(span),
    );
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoRequireImports>();
}
