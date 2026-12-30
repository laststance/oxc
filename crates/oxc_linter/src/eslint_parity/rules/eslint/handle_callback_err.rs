use oxc_ast::{AstKind, ast::FunctionType};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        ecma_regex::EcmaRegex,
        scope_manager::{DefinitionKind, ScopeManager},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Clone)]
pub struct HandleCallbackErr(Box<ErrorName>);

/// The option. A name that starts with `^` is a regular expression.
#[derive(Debug, Clone)]
enum ErrorName {
    Exact(String),
    Pattern(EcmaRegex),
}

impl Default for HandleCallbackErr {
    fn default() -> Self {
        Self(Box::new(ErrorName::Exact("err".to_string())))
    }
}



declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a function to use its error parameter.
    ///
    /// ### Why is this bad?
    ///
    /// Node.js passes an error as the first argument of a callback. A callback that never reads it
    /// goes on as if the call had worked.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// function loadData(err, data) {
    ///   doSomething();
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// function loadData(err, data) {
    ///   if (err) {
    ///     console.log(err.stack);
    ///   }
    ///   doSomething();
    /// }
    /// ```
    HandleCallbackErr,
    eslint,
    restriction,
    config = String,
    version = "1.100.0",
    short_description = "Require error handling in callbacks.",
);

impl Rule for HandleCallbackErr {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let name = serde_json::from_value::<DefaultRuleConfig<String>>(value)?.into_inner();
        if name.is_empty() {
            return Ok(Self::default());
        }
        Ok(Self(Box::new(if name.starts_with('^') {
            ErrorName::Pattern(EcmaRegex::new(&name, "u").map_err(serde::de::Error::custom)?)
        } else {
            ErrorName::Exact(name)
        })))
    }

    fn run_once(&self, ctx: &LintContext) {
        let mut scopes = None;
        for node in ctx.nodes() {
            match node.kind() {
                AstKind::ArrowFunctionExpression(_) => {}
                AstKind::Function(function)
                    if matches!(
                        function.r#type,
                        FunctionType::FunctionDeclaration | FunctionType::FunctionExpression
                    ) => {}
                _ => continue,
            }
            let scopes = scopes.get_or_insert_with(|| ScopeManager::new(ctx));
            let scope = scopes.scope_of(node.id(), ctx);
            let first_parameter = scopes.scopes[scope]
                .variables
                .iter()
                .map(|variable| &scopes.variables[*variable])
                .find(|variable| {
                    variable.defs.first().is_some_and(|def| def.kind == DefinitionKind::Parameter)
                });
            if let Some(parameter) = first_parameter
                && match &*self.0 {
                    ErrorName::Exact(name) => parameter.name == name,
                    ErrorName::Pattern(pattern) => pattern.is_match(parameter.name),
                }
                && parameter.references.is_empty()
            {
                ctx.diagnostic(
                    OxcDiagnostic::warn("Expected error to be handled.").with_label(node.span()),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<HandleCallbackErr>();
}
