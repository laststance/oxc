use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    context::LintContext, eslint_parity::utils::react_you_might_not_need_an_effect::EffectAnalysis,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoResetAllStateOnPropChange;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows an effect that sets all state of a component back when a prop changes.
    ///
    /// ### Why is this bad?
    ///
    /// React first renders the component with the new prop and the old state, and renders it again after
    /// the effect. A `key` on the component gives it new state in one step.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function Profile({ userId }) {
    ///   const [comment, setComment] = useState("");
    ///   useEffect(() => {
    ///     setComment("");
    ///   }, [userId]);
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function Page({ userId }) {
    ///   return <Profile key={userId} />;
    /// }
    /// ```
    NoResetAllStateOnPropChange,
    react_you_might_not_need_an_effect,
    correctness,
    version = "1.100.0",
    short_description = "Disallow resetting all state in an effect when a prop changes.",
);

impl Rule for NoResetAllStateOnPropChange {
    fn run_once(&self, ctx: &LintContext<'_>) {
        let analysis = EffectAnalysis::new(ctx);
        for effect in analysis.effects() {
            let owner = analysis.find_enclosing_component_or_hook(effect.node);
            // A hook cannot get a `key`
            if owner.is_some_and(|owner| analysis.is_custom_hook(owner)) {
                continue;
            }
            let Some(prop) = analysis.find_prop_used_to_reset_all_state(effect) else { continue };
            let name = analysis.format_owner(owner);
            ctx.diagnostic(
                OxcDiagnostic::warn(format!(
                    "Avoid resetting all state when the prop `{prop}` changes. Instead, add `key={{{prop}}}` where the parent renders {name}."
                ))
                .with_label(ctx.nodes().kind(effect.node).span()),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoResetAllStateOnPropChange>();
}
