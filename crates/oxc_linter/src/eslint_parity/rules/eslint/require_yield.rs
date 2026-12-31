use oxc_ast::{
    AstKind,
    ast::{Function, YieldExpression},
};
use oxc_ast_visit::{Visit, walk};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_syntax::scope::ScopeFlags;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{ast_utils::function_head_span, estree_nodes::is_function},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct RequireYield;

/// Looks for a `yield` that belongs to the generator whose body it walks.
struct YieldFinder {
    found: bool,
}

impl<'a> Visit<'a> for YieldFinder {
    fn visit_yield_expression(&mut self, _expression: &YieldExpression<'a>) {
        self.found = true;
    }

    fn visit_function(&mut self, function: &Function<'a>, flags: ScopeFlags) {
        // A nested generator keeps its own `yield`
        if !function.generator {
            walk::walk_function(self, function, flags);
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a generator function to have a `yield`.
    ///
    /// ### Why is this bad?
    ///
    /// A generator that never yields is likely a mistake, or does not need to be a generator.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// function* foo() {
    ///   return 10;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// function* foo() {
    ///   yield 5;
    ///   return 10;
    /// }
    /// ```
    RequireYield,
    eslint,
    correctness,
    tokens,
    version = "1.100.0",
    short_description = "Require generator functions to contain `yield`.",
);

impl Rule for RequireYield {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::Function(function) = node.kind() else { return };
        if !function.generator || !is_function(node.kind()) {
            return;
        }
        let Some(body) = &function.body else { return };
        // An empty generator is fine
        if body.directives.is_empty() && body.statements.is_empty() {
            return;
        }
        let mut finder = YieldFinder { found: false };
        finder.visit_function_body(body);
        if !finder.found {
            ctx.diagnostic(
                OxcDiagnostic::warn("This generator function does not have 'yield'.")
                    .with_label(function_head_span(node, ctx)),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<RequireYield>();
}
