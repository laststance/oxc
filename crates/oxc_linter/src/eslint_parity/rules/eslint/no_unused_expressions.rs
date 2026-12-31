use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        scope_manager::has_strict_mode,
        typescript_extends_b::{UnusedExpressionOptions, report_unused_expression},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoUnusedExpressions(Config);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
#[expect(clippy::struct_excessive_bools, reason = "these are the options of the original")]
struct Config {
    /// Whether to allow `a && b()`.
    allow_short_circuit: bool,
    /// Whether to allow `a ? b() : c()`.
    allow_ternary: bool,
    /// Whether to allow a template with a function in front of it.
    allow_tagged_templates: bool,
    /// Whether to report JSX that nothing uses.
    #[serde(rename = "enforceForJSX")]
    enforce_for_jsx: bool,
    /// Whether to ignore strings at the start of a file or function.
    ignore_directives: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports a statement that only works out a value and does nothing with it.
    ///
    /// ### Why is this bad?
    ///
    /// The statement has no effect. Often a call or an assignment is missing.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// isReady;
    /// isReady && list[0];
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// start();
    /// if (isReady) start();
    /// ```
    NoUnusedExpressions,
    eslint,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow unused expressions.",
);

impl Rule for NoUnusedExpressions {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let statement = match node.kind() {
            AstKind::ExpressionStatement(statement) => statement,
            // ES3 has no directives, so there it is a string that nothing uses
            AstKind::Directive(directive) if !has_strict_mode(ctx) => {
                if !self.0.ignore_directives {
                    report_unused_expression(directive.span, ctx);
                }
                return;
            }
            _ => return,
        };
        let options = UnusedExpressionOptions {
            allow_short_circuit: self.0.allow_short_circuit,
            allow_ternary: self.0.allow_ternary,
            allow_tagged_templates: self.0.allow_tagged_templates,
            enforce_for_jsx: self.0.enforce_for_jsx,
            ignore_directives: self.0.ignore_directives,
        };
        options.check(node, statement, &statement.expression, ctx);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnusedExpressions>();
}
