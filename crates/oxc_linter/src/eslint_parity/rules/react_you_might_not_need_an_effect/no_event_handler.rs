use rustc_hash::FxHashSet;

use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    context::LintContext, eslint_parity::utils::react_you_might_not_need_an_effect::EffectAnalysis,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoEventHandler;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows an effect that runs an action only if some state or prop has a value.
    ///
    /// ### Why is this bad?
    ///
    /// Such an effect stands in for an event handler. The code runs one render late, and it is hard to see
    /// what started it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function Form() {
    ///   const [data, setData] = useState(null);
    ///   useEffect(() => {
    ///     if (data) {
    ///       submit(data);
    ///     }
    ///   }, [data]);
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function Form() {
    ///   return <form onSubmit={(event) => submit(event.data)} />;
    /// }
    /// ```
    NoEventHandler,
    react_you_might_not_need_an_effect,
    correctness,
    version = "1.100.0",
    short_description = "Disallow using state and an effect as an event handler.",
);

impl Rule for NoEventHandler {
    fn run_once(&self, ctx: &LintContext<'_>) {
        let analysis = EffectAnalysis::new(ctx);
        for effect in analysis.effects().iter().filter(|effect| effect.cleanup.is_none()) {
            for function in analysis.get_synchronous_functions(effect) {
                for test in analysis.get_guard_tests(function) {
                    // A test can read the same value twice. It gets one report.
                    let mut sources = FxHashSet::default();
                    for reference in analysis.get_downstream_refs(test) {
                        if !analysis.is_synchronous(analysis.node(reference), function) {
                            continue;
                        }
                        let upstream = analysis.get_upstream_refs(reference);
                        let state =
                            upstream.iter().find(|reference| analysis.is_state(**reference));
                        let Some(source) = state.or_else(|| {
                            upstream.iter().find(|reference| analysis.is_prop(**reference))
                        }) else {
                            continue;
                        };
                        if !sources.insert(analysis.resolved(*source)) {
                            continue;
                        }
                        let name = analysis.name(*source);
                        let message = if state.is_some() {
                            format!(
                                "Avoid using state and effects as an event handler. Instead, move this code into the event handler that changes `{name}`."
                            )
                        } else {
                            format!(
                                "Avoid using props and effects as an event handler. Instead, move this code into the parent's event handler that changes `{name}`."
                            )
                        };
                        ctx.diagnostic(
                            OxcDiagnostic::warn(message)
                                .with_label(ctx.nodes().kind(analysis.node(reference)).span()),
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoEventHandler>();
}
