use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext, eslint_parity::utils::react_you_might_not_need_an_effect::EffectAnalysis,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoExternalStoreSubscription;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows an effect that subscribes to an external store and copies its value into state.
    ///
    /// ### Why is this bad?
    ///
    /// The state is out of date between the first render and the effect. React has
    /// `useSyncExternalStore` for this, which reads the current value in every render.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function Status() {
    ///   const [isOnline, setIsOnline] = useState(true);
    ///   useEffect(() => {
    ///     const update = () => setIsOnline(navigator.onLine);
    ///     update();
    ///     window.addEventListener("online", update);
    ///     return () => window.removeEventListener("online", update);
    ///   }, []);
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function Status() {
    ///   const isOnline = useSyncExternalStore(subscribe, () => navigator.onLine);
    /// }
    /// ```
    NoExternalStoreSubscription,
    react_you_might_not_need_an_effect,
    correctness,
    version = "1.100.0",
    short_description = "Disallow subscribing to an external store in an effect.",
);

impl Rule for NoExternalStoreSubscription {
    fn run_once(&self, ctx: &LintContext<'_>) {
        let analysis = EffectAnalysis::new(ctx);
        for effect in analysis.effects() {
            for setter in analysis.get_subscribed_state_setters(effect) {
                let Some(call) = analysis.get_call_expr(setter) else { continue };
                let Some(state) = analysis.get_state_name(setter) else { continue };
                ctx.diagnostic(
                    OxcDiagnostic::warn(format!(
                        "Avoid using an effect to subscribe to an external store. Instead, use `useSyncExternalStore` to manage `{state}`."
                    ))
                    .with_label(call.span),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoExternalStoreSubscription>();
}
