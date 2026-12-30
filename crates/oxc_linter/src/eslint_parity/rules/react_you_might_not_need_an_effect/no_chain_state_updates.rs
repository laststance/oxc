use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::react_you_might_not_need_an_effect::{EffectAnalysis, format_names},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoChainStateUpdates;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows an effect that sets state because other state changed.
    ///
    /// ### Why is this bad?
    ///
    /// Each link of such a chain renders the component one more time. The code that changes the first state
    /// can change the others too.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function Game() {
    ///   const [card, setCard] = useState(null);
    ///   const [round, setRound] = useState(1);
    ///   useEffect(() => {
    ///     setRound((round) => round + 1);
    ///   }, [card]);
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function Game() {
    ///   const [card, setCard] = useState(null);
    ///   const [round, setRound] = useState(1);
    ///   function play(card) {
    ///     setCard(card);
    ///     setRound(round + 1);
    ///   }
    /// }
    /// ```
    NoChainStateUpdates,
    react_you_might_not_need_an_effect,
    correctness,
    version = "1.100.0",
    short_description = "Disallow chaining state changes in an effect.",
);

impl Rule for NoChainStateUpdates {
    fn run_once(&self, ctx: &LintContext<'_>) {
        let analysis = EffectAnalysis::new(ctx);
        for effect in analysis.effects().iter().filter(|effect| effect.cleanup.is_none()) {
            let mut sources = Vec::new();
            for reference in analysis.dependency_refs(effect) {
                if analysis.is_state(reference) && !sources.contains(&analysis.name(reference)) {
                    sources.push(analysis.name(reference));
                }
            }
            if sources.is_empty() {
                continue;
            }
            let sources = format_names(&sources);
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
                        "Avoid chaining state changes. The effect sets `{state}` when the state {sources} changes. Instead, compute `{state}` during render, or set it in the same event handler that changes {sources}."
                    ))
                    .with_label(call.span),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoChainStateUpdates>();
}
