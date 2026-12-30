use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    context::LintContext,
    eslint_parity::utils::{estree_nodes::identifier_name, scope_manager::ScopeManager},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoNewSymbol;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `new Symbol()`.
    ///
    /// ### Why is this bad?
    ///
    /// `Symbol` is a function and not a constructor. Calling it with `new` throws a `TypeError`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// var foo = new Symbol("foo");
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// var foo = Symbol("foo");
    /// ```
    NoNewSymbol,
    eslint,
    correctness,
    version = "1.100.0",
    short_description = "Disallow `new` operators with the `Symbol` object.",
);

impl Rule for NoNewSymbol {
    fn run_once(&self, ctx: &LintContext) {
        let mut scopes = None;
        for node in ctx.nodes() {
            let AstKind::NewExpression(expression) = node.kind() else { continue };
            if identifier_name(&expression.callee) != Some("Symbol") {
                continue;
            }
            let scopes = scopes.get_or_insert_with(|| ScopeManager::new(ctx));
            let Some(variable) = scopes.variable_in(ScopeManager::GLOBAL, "Symbol") else { return };
            let variable = &scopes.variables[variable];
            let span = expression.callee.without_parentheses().span();
            if variable.defs.is_empty()
                && variable
                    .references
                    .iter()
                    .any(|reference| scopes.references[*reference].identifier.span == span)
            {
                ctx.diagnostic(
                    OxcDiagnostic::warn("`Symbol` cannot be called as a constructor.")
                        .with_label(span),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoNewSymbol>();
}
