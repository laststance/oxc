use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext, eslint_parity::utils::react_you_might_not_need_an_effect::EffectAnalysis,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoDerivedState;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows an effect that computes state from its dependencies.
    ///
    /// ### Why is this bad?
    ///
    /// The component renders once with the old state, and again after the effect. A value that comes from
    /// props or state needs no state of its own, because the code can compute it while React renders.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function Form() {
    ///   const [first, setFirst] = useState("");
    ///   const [name, setName] = useState("");
    ///   useEffect(() => {
    ///     setName(first + "!");
    ///   }, [first]);
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function Form() {
    ///   const [first, setFirst] = useState("");
    ///   const name = first + "!";
    /// }
    /// ```
    NoDerivedState,
    react_you_might_not_need_an_effect,
    correctness,
    version = "1.100.0",
    short_description = "Disallow storing derived state in an effect.",
);

impl Rule for NoDerivedState {
    fn run_once(&self, ctx: &LintContext<'_>) {
        let analysis = EffectAnalysis::new(ctx);
        for effect in analysis.effects().iter().filter(|effect| effect.cleanup.is_none()) {
            let variables = analysis.get_dependency_variables(effect);
            if variables.is_empty() {
                continue;
            }
            for setter in analysis.synchronous_state_setters(effect) {
                let Some(call) = analysis.get_call_expr(setter) else { continue };
                if !analysis.is_written_from(setter, &variables) {
                    continue;
                }
                let Some(state) = analysis.get_state_name(setter) else { continue };
                ctx.diagnostic(
                    OxcDiagnostic::warn(format!(
                        "Avoid storing derived state. Instead, compute `{state}` during render."
                    ))
                    .with_label(call.span),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoDerivedState>();
}
