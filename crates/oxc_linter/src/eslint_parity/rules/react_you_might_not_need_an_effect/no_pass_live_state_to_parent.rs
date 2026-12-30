use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::react_you_might_not_need_an_effect::{EffectAnalysis, format_names},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoPassLiveStateToParent;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows an effect that passes state to a function from the props.
    ///
    /// ### Why is this bad?
    ///
    /// The parent hears about the change only after the component has rendered, and then renders again.
    /// State that the parent needs belongs in the parent.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function Toggle({ onChange }) {
    ///   const [isOn, setIsOn] = useState(false);
    ///   useEffect(() => {
    ///     onChange(isOn);
    ///   }, [isOn, onChange]);
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function Toggle({ isOn, onChange }) {
    ///   return <button onClick={() => onChange(!isOn)} />;
    /// }
    /// ```
    NoPassLiveStateToParent,
    react_you_might_not_need_an_effect,
    correctness,
    version = "1.100.0",
    short_description = "Disallow passing live state to parents in an effect.",
);

impl Rule for NoPassLiveStateToParent {
    fn run_once(&self, ctx: &LintContext<'_>) {
        let analysis = EffectAnalysis::new(ctx);
        for effect in analysis.effects() {
            for callback in analysis.synchronous_prop_calls(effect) {
                let Some(call) = analysis.get_call_expr(callback) else { continue };
                let state: Vec<_> = analysis
                    .get_args_upstream_refs(callback, |reference| analysis.is_prop(reference))
                    .into_iter()
                    .filter(|reference| analysis.is_state(*reference))
                    .map(|reference| analysis.name(reference))
                    .collect();
                if state.is_empty() {
                    continue;
                }
                let state = format_names(&state);
                let owner = analysis.find_enclosing_component_or_hook(effect.node);
                let name = analysis.format_owner(owner);
                let message = if owner.is_some_and(|owner| analysis.is_custom_hook(owner)) {
                    format!(
                        "Avoid passing live state to parents in an effect. Instead, return {state} from {name}."
                    )
                } else {
                    format!(
                        "Avoid passing live state to parents in an effect. Instead, lift {state} to the parent and pass it down to {name} as a prop."
                    )
                };
                ctx.diagnostic(OxcDiagnostic::warn(message).with_label(call.span));
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoPassLiveStateToParent>();
}
