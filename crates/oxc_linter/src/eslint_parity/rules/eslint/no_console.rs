use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        ast_utils::static_string_value,
        eslint_b::is_in_statement_list,
        eslint_blocks::member_expression,
        estree_nodes::{is_expression, parent},
        scope_manager::ScopeManager,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoConsole(Box<NoConsoleConfig>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct NoConsoleConfig {
    /// Methods of `console` that are fine.
    allow: Vec<String>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows calls and reads of methods of `console`.
    ///
    /// ### Why is this bad?
    ///
    /// Messages for debugging should not reach the users of a web page.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// console.log("here");
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// Console.log("here");
    /// ```
    NoConsole,
    eslint,
    restriction,
    tokens,
    suggestion,
    config = NoConsoleConfig,
    version = "1.100.0",
    short_description = "Disallow the use of `console`.",
);

impl Rule for NoConsole {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<NoConsoleConfig>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext) {
        let text = ctx.source_text();
        // Most files never mention it, and `\u` can spell it too
        if !text.contains("console") && !text.contains("\\u") {
            return;
        }
        let scopes = ctx.scope_manager();
        let global = scopes.variable_in(ScopeManager::GLOBAL, "console");
        let references = match global {
            // A script that declares its own `console` may do with it what it likes
            Some(variable) if !scopes.variables[variable].defs.is_empty() => return,
            Some(variable) => &scopes.variables[variable].references,
            None => &scopes.global_scope().through,
        };
        for reference in references {
            let identifier = scopes.references[*reference].identifier;
            if identifier.name == "console" {
                self.check(identifier.node, identifier.span, ctx);
            }
        }
    }
}

impl NoConsole {
    /// Reports `console.x` if `id` is the `console` of a member expression.
    fn check(&self, id: NodeId, id_span: Span, ctx: &LintContext) {
        let member = parent(id, ctx);
        let Some(parts) = member_expression(member, ctx) else { return };
        if parts.object != id_span {
            return;
        }
        let property = match member.kind() {
            AstKind::StaticMemberExpression(member) => Some(member.property.name.to_string()),
            AstKind::ComputedMemberExpression(member) => static_string_value(&member.expression),
            AstKind::TSQualifiedName(name) => Some(name.right.name.to_string()),
            _ => None,
        };
        // The original never allows an empty name
        if property.is_some_and(|name| !name.is_empty() && self.0.allow.contains(&name)) {
            return;
        }

        let message = if self.0.allow.is_empty() {
            "Unexpected console statement.".to_string()
        } else {
            format!(
                "Unexpected console statement. Only these console methods are allowed: {}.",
                self.0.allow.join(", ")
            )
        };
        let diagnostic = OxcDiagnostic::warn(message).with_label(parts.span);
        let Some(statement) = removable_statement(member.id(), ctx) else {
            ctx.diagnostic(diagnostic);
            return;
        };
        let suggestion = match member.kind() {
            AstKind::StaticMemberExpression(member) => {
                format!("Remove the console.{}().", member.property.name)
            }
            AstKind::PrivateFieldExpression(member) => {
                format!("Remove the console.{}().", member.field.name)
            }
            _ => "Remove the console method call.".to_string(),
        };
        ctx.diagnostic_with_suggestion(diagnostic, |fixer| {
            fixer.delete_range(statement).with_message(suggestion)
        });
    }
}

/// The statement that a suggestion can remove: only a call of the member, in a list of statements,
/// and only if the lines around it keep their meaning.
fn removable_statement(member: NodeId, ctx: &LintContext) -> Option<Span> {
    let call = parent(member, ctx);
    let AstKind::CallExpression(call_expression) = call.kind() else { return None };
    if !is_expression(&call_expression.callee, member) {
        return None;
    }
    let statement = parent(call.id(), ctx);
    if !matches!(statement.kind(), AstKind::ExpressionStatement(_))
        || !is_in_statement_list(statement.id(), ctx)
    {
        return None;
    }
    let span = statement.span();
    let source_code = ctx.source_code();
    let joins_lines = source_code.token_after(span.end).is_some_and(|after| {
        let after = source_code.value(after);
        after.starts_with(['-', '[', '(', '/', '+', '`']) && after != "++" && after != "--"
    }) && source_code
        .token_before(span.start)
        .is_some_and(|before| !matches!(source_code.value(before), ":" | ";" | "{"));
    (!joins_lines).then_some(span)
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoConsole>();
}
