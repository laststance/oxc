use oxc_ast::{AstKind, ast::BindingPattern};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::eslint_react::{Settings, callee_name, find_variable, parent},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUnusedState;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Finds state variables of `useState` that no code reads.
    ///
    /// ### Why is this bad?
    ///
    /// A state variable that nothing reads still makes the component render again on every update.
    /// Remove it, or use a ref if you only need to remember a value.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function Counter() {
    ///   const [count, setCount] = useState(0);
    ///   return <button onClick={() => setCount(1)}>Reset</button>;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function Counter() {
    ///   const [count, setCount] = useState(0);
    ///   return <button onClick={() => setCount(count + 1)}>{count}</button>;
    /// }
    /// ```
    NoUnusedState,
    eslint_react,
    correctness,
    alias = "x-no-unused-state",
    version = "1.100.0",
    short_description = "Disallow state variables that are never read.",
);

impl Rule for NoUnusedState {
    fn run_once(&self, ctx: &LintContext) {
        let settings = Settings::from_context(ctx);
        let additional_state_hooks = settings.additional_state_hooks.matcher();
        for node in ctx.nodes().iter() {
            let AstKind::CallExpression(call) = node.kind() else { continue };
            let is_state_hook = callee_name(&call.callee)
                .is_some_and(|name| name == "useState" || additional_state_hooks.is_match(name));
            if !is_state_hook {
                continue;
            }
            let AstKind::VariableDeclarator(declarator) = parent(node.kind(), ctx) else {
                continue;
            };
            let BindingPattern::ArrayPattern(pattern) = &declarator.id else { continue };
            let Some(BindingPattern::BindingIdentifier(state)) =
                pattern.elements.first().and_then(|element| element.as_binding_pattern())
            else {
                continue;
            };
            // `count++` reads the value too, but the original counts it as a write
            let scopes = ctx.scope_manager();
            let state_node = AstKind::BindingIdentifier(state);
            let Some(variable) = find_variable(&state.name, state_node, ctx) else { continue };
            let is_read = scopes.variables[variable]
                .references
                .iter()
                .any(|reference| !scopes.references[*reference].is_write);
            if !is_read {
                ctx.diagnostic(
                    OxcDiagnostic::warn(format!(
                        "State variable '{}' is defined but never used.",
                        state.name
                    ))
                    .with_label(state.span),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnusedState>();
}
