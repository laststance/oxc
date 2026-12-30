use oxc_ast::ast::CallExpression;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        react_you_might_not_need_an_effect::{EffectAnalysis, format_names},
        scope_manager::ReferenceIndex,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoPassDataToParent;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows an effect that passes data to a function from the props.
    ///
    /// ### Why is this bad?
    ///
    /// Data should go from a parent to its children. When a child loads it and hands it up, the parent
    /// renders without the data first, and errors are hard to trace.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function Child({ onFetched }) {
    ///   const data = useSomeAPI();
    ///   useEffect(() => {
    ///     onFetched(data);
    ///   }, [onFetched, data]);
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function Parent() {
    ///   const data = useSomeAPI();
    ///   return <Child data={data} />;
    /// }
    /// ```
    NoPassDataToParent,
    react_you_might_not_need_an_effect,
    correctness,
    version = "1.100.0",
    short_description = "Disallow passing data to parents in an effect.",
);

impl Rule for NoPassDataToParent {
    fn run_once(&self, ctx: &LintContext<'_>) {
        let analysis = EffectAnalysis::new(ctx);
        for effect in analysis.effects().iter().filter(|effect| effect.cleanup.is_none()) {
            for callback in analysis.synchronous_prop_calls(effect) {
                if analysis.is_ref_call(callback) {
                    continue;
                }
                let Some(call) = analysis.get_call_expr(callback) else { continue };
                let names = data_names(callback, call, &analysis);
                if names.is_empty() {
                    continue;
                }
                let data = format_names(&names);
                let owner = analysis.find_enclosing_component_or_hook(effect.node);
                let name = analysis.format_owner(owner);
                let message = if owner.is_some_and(|owner| analysis.is_custom_hook(owner)) {
                    format!(
                        "Avoid passing data to parents in an effect. Instead, return {data} from {name}."
                    )
                } else {
                    format!(
                        "Avoid passing data to parents in an effect. Instead, load or compute {data} in the parent and pass it down to {name} as a prop."
                    )
                };
                ctx.diagnostic(OxcDiagnostic::warn(message).with_label(call.span));
            }
        }
    }
}

/// Names the data in a call that the parent could read itself, each once.
///
/// It is a value of a hook, a global, or what a call of a global, an import or a prop returns.
fn data_names(
    callback: ReferenceIndex,
    call: &CallExpression<'_>,
    analysis: &EffectAnalysis<'_, '_>,
) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let mut add = |name: String| {
        if !names.contains(&name) {
            names.push(name);
        }
    };
    for reference in
        analysis.get_args_upstream_refs(callback, |reference| analysis.is_prop(reference))
    {
        if analysis.is_external_hook_value(reference) {
            add(analysis.name(reference).to_string());
        }
    }
    for argument in &call.arguments {
        for reference in analysis.get_downstream_refs(argument.node_id()) {
            let is_called_prop =
                || analysis.is_prop(reference) && analysis.get_call_expr(reference).is_some();
            if analysis.is_external_source(reference)
                || analysis.is_global_alias(reference)
                || is_called_prop()
            {
                add(analysis.format_reference(reference));
            }
        }
    }
    names
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoPassDataToParent>();
}
