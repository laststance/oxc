use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::Statement};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    AstNode,
    context::LintContext,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct NoLabels {
    /// Allow a label on a loop.
    allow_loop: bool,
    /// Allow a label on a `switch`.
    allow_switch: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows labeled statements.
    ///
    /// ### Why is this bad?
    ///
    /// Labels are rare, and jumps to them are hard to follow.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// label: while (true) { break label; }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// while (true) { break; }
    /// ```
    NoLabels,
    eslint,
    style,
    config = NoLabels,
    version = "1.100.0",
    short_description = "Disallow labeled statements.",
);

fn report(message: &'static str, span: Span, ctx: &LintContext) {
    ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
}

impl NoLabels {
    /// Whether the options allow a label on this statement.
    fn is_allowed(&self, body: &Statement) -> bool {
        match body {
            Statement::DoWhileStatement(_)
            | Statement::WhileStatement(_)
            | Statement::ForStatement(_)
            | Statement::ForInStatement(_)
            | Statement::ForOfStatement(_) => self.allow_loop,
            Statement::SwitchStatement(_) => self.allow_switch,
            _ => false,
        }
    }

    /// Reports a `break` or `continue` whose label is on a statement that may not have one.
    fn check_jump(
        &self,
        label: &str,
        message: &'static str,
        node: &AstNode,
        span: Span,
        ctx: &LintContext,
    ) {
        let statement = ctx.nodes().ancestor_kinds(node.id()).find_map(|kind| match kind {
            AstKind::LabeledStatement(statement) if statement.label.name == label => {
                Some(statement)
            }
            _ => None,
        });
        if !statement.is_some_and(|statement| self.is_allowed(&statement.body)) {
            report(message, span, ctx);
        }
    }
}

impl Rule for NoLabels {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::LabeledStatement(statement) => {
                if !self.is_allowed(&statement.body) {
                    report("Unexpected labeled statement.", statement.span, ctx);
                }
            }
            AstKind::BreakStatement(statement) => {
                if let Some(label) = &statement.label {
                    let message = "Unexpected label in break statement.";
                    self.check_jump(&label.name, message, node, statement.span, ctx);
                }
            }
            AstKind::ContinueStatement(statement) => {
                if let Some(label) = &statement.label {
                    let message = "Unexpected label in continue statement.";
                    self.check_jump(&label.name, message, node, statement.span, ctx);
                }
            }
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoLabels>();
}
