use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::laststance_react_next::{StableKind, find_unstable_props},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct PreferUsememoMightWork;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires `useMemo` for an object or array prop of a component with a capital letter.
    ///
    /// ### Why is this bad?
    ///
    /// The new reference on every render makes `memo` of the child useless.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <List options={{ dense }} />;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// const options = useMemo(() => ({ dense }), [dense]);
    /// <List options={options} />;
    /// ```
    PreferUsememoMightWork,
    laststance_react_next,
    perf,
    version = "1.100.0",
    short_description = "Require `useMemo` for objects and arrays passed to components.",
);

impl Rule for PreferUsememoMightWork {
    fn run_once(&self, ctx: &LintContext) {
        for found in find_unstable_props(StableKind::Value, false, ctx) {
            let (component, prop) = (found.component, found.prop);
            let message = match found.variable {
                None => format!(
                    "Component \"{component}\" receives a new object/array for prop \"{prop}\". Wrap it with useMemo to keep the value stable."
                ),
                Some(variable) => format!(
                    "Value \"{variable}\" passed to component \"{component}\" via prop \"{prop}\" is not wrapped in useMemo. Wrap it with useMemo to avoid unnecessary renders."
                ),
            };
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(found.span));
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferUsememoMightWork>();
}
