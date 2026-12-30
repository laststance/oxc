use oxc_ast::{
    AstKind,
    ast::{Expression, Statement},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::GetSpan;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::estree_nodes::{is_expression, is_function},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Clone)]
#[expect(clippy::box_collection, reason = "a rule must fit in 16 bytes")]
pub struct CallbackReturn(Box<Vec<String>>);

impl Default for CallbackReturn {
    fn default() -> Self {
        Self(Box::new(["callback", "cb", "next"].map(ToString::to_string).to_vec()))
    }
}

/// Matches `a`, `a.b` and longer chains. The original does not look at names in brackets.
fn contains_only_identifiers(expression: &Expression) -> bool {
    let expression = expression.without_parentheses();
    match expression.as_member_expression() {
        Some(member) => {
            let object = member.object().without_parentheses();
            matches!(object, Expression::Identifier(_))
                || (object.is_member_expression() && contains_only_identifiers(object))
        }
        None => matches!(expression, Expression::Identifier(_)),
    }
}

/// Matches `cb()` and `a && cb()` as a whole statement.
fn is_callback_statement(call: NodeId, statement: Option<&Statement>) -> bool {
    let Some(Statement::ExpressionStatement(statement)) = statement else { return false };
    is_expression(&statement.expression, call)
        || match statement.expression.without_parentheses() {
            Expression::BinaryExpression(expression) => is_expression(&expression.right, call),
            Expression::PrivateInExpression(expression) => is_expression(&expression.right, call),
            Expression::LogicalExpression(expression) => is_expression(&expression.right, call),
            _ => false,
        }
}

/// Whether the call ends the block, alone or with a `return` after it.
fn is_last_in_block(call: NodeId, statements: &[Statement], is_function_body: bool) -> bool {
    match statements {
        [.., last] if is_function_body && is_callback_statement(call, Some(last)) => true,
        [.., before, Statement::ReturnStatement(_)] => is_callback_statement(call, Some(before)),
        _ => false,
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a `return` right after or together with a call to a callback.
    ///
    /// ### Why is this bad?
    ///
    /// Code after the call still runs. If it calls the callback again, the caller sees two results
    /// for one request.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// function foo(err, callback) {
    ///   if (err) {
    ///     callback(err);
    ///   }
    ///   callback();
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// function foo(err, callback) {
    ///   if (err) {
    ///     return callback(err);
    ///   }
    ///   callback();
    /// }
    /// ```
    CallbackReturn,
    eslint,
    restriction,
    config = Vec<String>,
    version = "1.100.0",
    short_description = "Require `return` statements after callbacks.",
);

impl Rule for CallbackReturn {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let callbacks =
            serde_json::from_value::<DefaultRuleConfig<Option<Vec<String>>>>(value)?.into_inner();
        Ok(callbacks.map_or_else(Self::default, |callbacks| Self(Box::new(callbacks))))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::CallExpression(call) = node.kind() else { return };
        let callee = call.callee.without_parentheses();
        if !contains_only_identifiers(callee) {
            return;
        }
        let callee = ctx.source_range(callee.span());
        if !self.0.iter().any(|callback| callback == callee) {
            return;
        }
        for ancestor in ctx.nodes().ancestor_kinds(node.id()) {
            let is_handled = match ancestor {
                AstKind::ReturnStatement(_) | AstKind::ArrowFunctionExpression(_) => true,
                AstKind::BlockStatement(block) => is_last_in_block(node.id(), &block.body, false),
                AstKind::FunctionBody(body) => is_last_in_block(node.id(), &body.statements, true),
                _ => continue,
            };
            if is_handled {
                return;
            }
            break;
        }
        // Outside of a function there is nothing to return from
        if ctx.nodes().ancestor_kinds(node.id()).any(is_function) {
            ctx.diagnostic(
                OxcDiagnostic::warn("Expected return with your callback function.")
                    .with_label(call.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<CallbackReturn>();
}
