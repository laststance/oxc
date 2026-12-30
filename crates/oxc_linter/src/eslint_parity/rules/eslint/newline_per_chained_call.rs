use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{Expression, MemberExpression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::source_code::is_line_break,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NewlinePerChainedCall(Config);

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Config {
    /// Longest chain of calls that may stay on one line.
    ignore_chain_with_depth: usize,
}

impl Default for Config {
    fn default() -> Self {
        Self { ignore_chain_with_depth: 2 }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a line break after each call in a long method chain.
    ///
    /// ### Why is this bad?
    ///
    /// Long chains on one line are hard to read and to diff.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// $("p").first().css("color", "red").hide();
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// $("p")
    ///   .first()
    ///   .css("color", "red")
    ///   .hide();
    /// ```
    NewlinePerChainedCall,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Require a newline after each call in a method chain.",
);

/// Unwraps the parentheses and optional chain that ESTree does not count here.
fn unwrap<'n, 'a>(expression: &'n Expression<'a>) -> &'n Expression<'a> {
    expression.without_parentheses()
}

/// The callee of an expression, if it is a member expression.
fn member_callee<'n, 'a>(expression: &'n Expression<'a>) -> Option<&'n MemberExpression<'a>> {
    match unwrap(expression) {
        Expression::ChainExpression(chain) => chain.expression.as_member_expression(),
        other => other.as_member_expression(),
    }
}

/// The callee of a call or a `new`, also inside an optional chain.
fn callee_of<'n, 'a>(expression: &'n Expression<'a>) -> Option<&'n Expression<'a>> {
    match unwrap(expression) {
        Expression::CallExpression(call) => Some(&call.callee),
        Expression::NewExpression(new) => Some(&new.callee),
        Expression::ChainExpression(chain) => match &chain.expression {
            oxc_ast::ast::ChainElement::CallExpression(call) => Some(&call.callee),
            _ => None,
        },
        _ => None,
    }
}

impl Rule for NewlinePerChainedCall {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::CallExpression(call) = node.kind() else { return };
        let Some(callee) = member_callee(&call.callee) else { return };

        // Counts the calls down the chain
        let mut object = Some(callee.object());
        let mut depth = 1;
        while let Some(inner) = object.and_then(callee_of) {
            depth += 1;
            object = member_callee(inner).map(MemberExpression::object);
        }
        if depth <= self.0.ignore_chain_with_depth {
            return;
        }
        let object = unwrap(callee.object()).span();
        let (property, computed) = match callee {
            MemberExpression::ComputedMemberExpression(member) => {
                (member.expression.without_parentheses().span(), true)
            }
            MemberExpression::StaticMemberExpression(member) => (member.property.span, false),
            MemberExpression::PrivateFieldExpression(member) => (member.field.span, false),
        };
        let source_code = ctx.source_code();
        if !source_code.is_same_line(object.end, property.start) {
            return;
        }
        let mut first_after = source_code.token_after(object.end);
        while let Some(token) = first_after.filter(|token| token.kind() == Kind::RParen) {
            first_after = source_code.token_after(token.end());
        }
        let Some(first_after) = first_after else { return };

        let prefix = match (computed, callee.optional()) {
            (true, true) => "?.[",
            (true, false) => "[",
            (false, true) => "?.",
            (false, false) => ".",
        };
        let text = source_code.text_of(property);
        let mut lines = text.split(is_line_break);
        let first_line = lines.next().unwrap_or_default();
        let suffix = if computed && lines.next().is_none() { "]" } else { "" };
        ctx.diagnostic_with_fix(
            OxcDiagnostic::warn(format!(
                "Expected line break before `{prefix}{first_line}{suffix}`."
            ))
            .with_label(Span::new(first_after.start(), callee.span().end)),
            |fixer| fixer.insert_text_before_range(first_after.span(), "\n"),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NewlinePerChainedCall>();
}
