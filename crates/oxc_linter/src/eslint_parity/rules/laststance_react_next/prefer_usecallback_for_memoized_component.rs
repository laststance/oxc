use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::laststance_react_next::{StableKind, find_unstable_props},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct PreferUsecallbackForMemoizedComponent;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires `useCallback` for a function prop of a component that the file wraps in `memo`.
    ///
    /// ### Why is this bad?
    ///
    /// The new reference on every render makes `memo` of the child useless.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// const Form = memo(Fields);
    /// <Form onSave={() => save(id)} />;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// const onSave = useCallback(() => save(id), [id]);
    /// <Form onSave={onSave} />;
    /// ```
    PreferUsecallbackForMemoizedComponent,
    laststance_react_next,
    perf,
    version = "1.100.0",
    short_description = "Require `useCallback` for functions passed to memoized components.",
);

impl Rule for PreferUsecallbackForMemoizedComponent {
    fn run_once(&self, ctx: &LintContext) {
        for found in find_unstable_props(StableKind::Function, true, ctx) {
            let (component, prop) = (found.component, found.prop);
            let message = match found.variable {
                None => format!(
                    "Memoized component \"{component}\" receives a new inline function for prop \"{prop}\". Wrap it with useCallback to keep the reference stable."
                ),
                Some(variable) => format!(
                    "Function \"{variable}\" passed to memoized component \"{component}\" via prop \"{prop}\" is not wrapped in useCallback. Wrap it with useCallback to avoid breaking memoization."
                ),
            };
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(found.span));
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferUsecallbackForMemoizedComponent>();
}
