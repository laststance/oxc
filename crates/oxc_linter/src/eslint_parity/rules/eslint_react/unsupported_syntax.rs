use rustc_hash::FxHashSet;

use oxc_ast::{AstKind, ast::CallExpression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    context::LintContext,
    eslint_parity::utils::eslint_react::{
        DEFAULT_COMPONENT_DETECTION_HINT, enclosing_function, function_components, hooks,
        identifier_name, unwrap_expression,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct UnsupportedSyntax;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `eval` and `with` inside components and Hooks.
    ///
    /// ### Why is this bad?
    ///
    /// Nobody can tell from the code which variables `eval` and `with` read or change. The React
    /// Compiler does not support them and skips such a component.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function Total({ formula }) {
    ///   const total = eval(formula);
    ///   return <p>{total}</p>;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function Total({ price, count }) {
    ///   const total = price * count;
    ///   return <p>{total}</p>;
    /// }
    /// ```
    UnsupportedSyntax,
    eslint_react,
    correctness,
    alias = "x-unsupported-syntax",
    version = "1.100.0",
    short_description = "Disallow syntax that the React Compiler does not support.",
);

/// `isEvalCall`: whether a call is `eval()` or `globalThis.eval()`.
fn is_eval_call(call: &CallExpression<'_>) -> bool {
    match unwrap_expression(&call.callee) {
        AstKind::StaticMemberExpression(member) => {
            member.property.name == "eval"
                && identifier_name(unwrap_expression(&member.object)) == Some("globalThis")
        }
        callee => identifier_name(callee) == Some("eval"),
    }
}

impl Rule for UnsupportedSyntax {
    fn run_once(&self, ctx: &LintContext<'_>) {
        let found: Vec<_> = ctx
            .nodes()
            .iter()
            .filter_map(|node| {
                let message = match node.kind() {
                    AstKind::CallExpression(call) if is_eval_call(call) => {
                        "Do not use 'eval' inside components or hooks. 'eval' cannot be statically analyzed and is not supported by React Compiler."
                    }
                    AstKind::WithStatement(_) => {
                        "Do not use 'with' statements inside components or hooks. 'with' changes scope dynamically and is not supported by React Compiler."
                    }
                    _ => return None,
                };
                Some((node.kind(), enclosing_function(node.kind(), ctx)?, message))
            })
            .collect();
        // Few files have any, and finding the components costs more than the rest of the rule
        if found.is_empty() {
            return;
        }
        let functions: FxHashSet<_> = function_components(DEFAULT_COMPONENT_DETECTION_HINT, ctx)
            .iter()
            .map(|component| component.node.node_id())
            .chain(hooks(ctx).iter().map(|hook| hook.node.node_id()))
            .collect();
        for (node, function, message) in found {
            if functions.contains(&function.node_id()) {
                ctx.diagnostic(OxcDiagnostic::warn(message).with_label(node.span()));
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<UnsupportedSyntax>();
}
