use rustc_hash::FxHashSet;

use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::react_you_might_not_need_an_effect::{EffectAnalysis, format_names},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoAdjustStateOnPropChange;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows an effect that sets state because a prop, a context or a value of another hook changed.
    ///
    /// ### Why is this bad?
    ///
    /// The component renders once with the new prop and the old state, and again after the effect. State can
    /// change while React renders, or the code can do without it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function List({ items }) {
    ///   const [selection, setSelection] = useState(null);
    ///   const [isOpen, setIsOpen] = useState(true);
    ///   useEffect(() => {
    ///     setSelection(null);
    ///   }, [items]);
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function List({ items }) {
    ///   const [selectedId, setSelectedId] = useState(null);
    ///   const selection = items.find((item) => item.id === selectedId) ?? null;
    /// }
    /// ```
    NoAdjustStateOnPropChange,
    react_you_might_not_need_an_effect,
    correctness,
    version = "1.100.0",
    short_description = "Disallow adjusting state in an effect when an external value changes.",
);

impl Rule for NoAdjustStateOnPropChange {
    fn run_once(&self, ctx: &LintContext<'_>) {
        let analysis = EffectAnalysis::new(ctx);
        for effect in analysis.effects() {
            let dependencies = analysis.dependency_refs(effect);
            // `no-chain-state-updates` reports these
            if dependencies.iter().any(|reference| analysis.is_state(*reference)) {
                continue;
            }
            // `no-reset-all-state-on-prop-change` reports a full reset, but not in a hook
            let owner = analysis.find_enclosing_component_or_hook(effect.node);
            if !owner.is_some_and(|owner| analysis.is_custom_hook(owner))
                && analysis.find_prop_used_to_reset_all_state(effect).is_some()
            {
                continue;
            }
            let mut variables = FxHashSet::default();
            let triggers: Vec<_> = dependencies
                .into_iter()
                .filter(|reference| analysis.is_external_value(*reference))
                .filter(|reference| variables.insert(analysis.resolved(*reference)))
                .map(|reference| analysis.name(reference))
                .collect();
            if triggers.is_empty() {
                continue;
            }
            let values = format_names(&triggers);
            let variables = analysis.get_dependency_variables(effect);
            for setter in analysis.synchronous_state_setters(effect) {
                let Some(call) = analysis.get_call_expr(setter) else { continue };
                // `no-derived-state` reports state that comes from a dependency
                if analysis.is_written_from(setter, &variables) {
                    continue;
                }
                let Some(state) = analysis.get_state_name(setter) else { continue };
                ctx.diagnostic(
                    OxcDiagnostic::warn(format!(
                        "Avoid adjusting state in response to {values}. Instead, update `{state}` during render, guarded by a comparison with a state variable that stores the previous value; an unguarded setter re-renders forever. Or refactor the state so it needs no adjustment."
                    ))
                    .with_label(call.span),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoAdjustStateOnPropChange>();
}
