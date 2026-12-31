use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        ast_utils::static_member_name,
        reference_tracker::{TraceMap, global_references},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoObjCalls;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows calls of `Math`, `JSON`, `Reflect`, `Atomics`, `Intl`, `Temporal` and
    /// `globalThis`.
    ///
    /// ### Why is this bad?
    ///
    /// They are objects, not functions, so a call throws a `TypeError`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// var math = Math();
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// var area = 2 * Math.PI * radius;
    /// ```
    NoObjCalls,
    eslint,
    correctness,
    version = "1.100.0",
    short_description = "Disallow calling global object properties as functions.",
);

/// The globals that cannot be called, in the order of the original.
const NON_CALLABLE: &[(&str, TraceMap)] = &[
    ("Atomics", TraceMap::CALL_OR_CONSTRUCT),
    ("JSON", TraceMap::CALL_OR_CONSTRUCT),
    ("Math", TraceMap::CALL_OR_CONSTRUCT),
    ("Reflect", TraceMap::CALL_OR_CONSTRUCT),
    ("Intl", TraceMap::CALL_OR_CONSTRUCT),
    ("Temporal", TraceMap::CALL_OR_CONSTRUCT),
    ("globalThis", TraceMap::CALL_OR_CONSTRUCT),
];

/// What the message calls the callee. The original prints `undefined` or `null` without a name.
fn callee_name(callee: &Expression) -> String {
    let callee = callee.without_parentheses();
    let member = match callee {
        Expression::Identifier(id) => return id.name.to_string(),
        Expression::ChainExpression(chain) => chain.expression.as_member_expression(),
        callee => callee.as_member_expression(),
    };
    member.map_or_else(
        || "undefined".to_string(),
        |member| static_member_name(member).unwrap_or_else(|| "null".to_string()),
    )
}

impl Rule for NoObjCalls {
    fn run_once(&self, ctx: &LintContext) {
        for reference in global_references(ctx, NON_CALLABLE) {
            let node = ctx.nodes().get_node(reference.node);
            let callee = match node.kind() {
                AstKind::CallExpression(call) => &call.callee,
                AstKind::NewExpression(new) => &new.callee,
                _ => continue,
            };
            let Some(global) = reference.path.first() else { continue };
            let name = callee_name(callee);
            let message = if name == *global {
                format!("'{name}' is not a function.")
            } else {
                format!("'{name}' is reference to '{global}', which is not a function.")
            };
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(node.span()));
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoObjCalls>();
}
