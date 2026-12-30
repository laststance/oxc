use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext, eslint_parity::utils::react_you_might_not_need_an_effect::EffectAnalysis,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoInitializeState;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows an effect that only sets the first value of state.
    ///
    /// ### Why is this bad?
    ///
    /// The component renders without the value, and again after the effect. `useState` can take the value
    /// right away.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function Counter() {
    ///   const [count, setCount] = useState();
    ///   useEffect(() => {
    ///     setCount(0);
    ///   }, []);
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function Counter() {
    ///   const [count, setCount] = useState(0);
    /// }
    /// ```
    NoInitializeState,
    react_you_might_not_need_an_effect,
    correctness,
    version = "1.100.0",
    short_description = "Disallow initializing state in an effect.",
);

impl Rule for NoInitializeState {
    fn run_once(&self, ctx: &LintContext<'_>) {
        let analysis = EffectAnalysis::new(ctx);
        for effect in analysis.effects() {
            // A setter never changes, so an effect that depends on setters runs once
            let runs_once = effect.deps_refs.iter().all(|reference| {
                analysis
                    .some_upstream_ref(*reference, |reference| analysis.is_state_setter(reference))
            });
            if !runs_once {
                continue;
            }
            // `no-external-store-subscription` reports these
            let subscribed = analysis.get_subscribed_state_setters(effect);
            for setter in analysis.synchronous_state_setters(effect) {
                if subscribed.contains(&setter) {
                    continue;
                }
                let Some(call) = analysis.get_call_expr(setter) else { continue };
                let Some(state) = analysis.get_state_name(setter) else { continue };
                let value = call.arguments.first().map_or_else(
                    || "undefined".to_string(),
                    |argument| analysis.format_argument(argument.node_id()),
                );
                ctx.diagnostic(
                    OxcDiagnostic::warn(format!(
                        "Avoid initializing state in an effect. Instead, initialize `{state}` with `useState({value})` and remove this setter call. For SSR hydration, prefer `useSyncExternalStore`."
                    ))
                    .with_label(call.span),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoInitializeState>();
}
