use rustc_hash::FxHashSet;

use oxc_ast::{
    AstKind,
    ast::{Function, FunctionType},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_ecmascript::BoundNames;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;
use oxc_str::Ident;

use crate::{
    context::LintContext, eslint_parity::utils::scope_manager::DefinitionKind, rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoDupeArgs;

/// Quick check that spares most files the scope analysis.
fn has_duplicate(function: &Function) -> bool {
    let mut names = FxHashSet::default();
    if function.this_param.is_some() {
        names.insert(Ident::from("this"));
    }
    let mut duplicate = false;
    function.params.bound_names(&mut |identifier| duplicate |= !names.insert(identifier.name));
    duplicate
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows two parameters with the same name in a function.
    ///
    /// ### Why is this bad?
    ///
    /// Only the last of them is reachable, so the first is most likely a typing mistake.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// function foo(a, b, a) {
    ///   console.log("value of the second a:", a);
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// function foo(a, b, c) {
    ///   console.log(a, b, c);
    /// }
    /// ```
    NoDupeArgs,
    eslint,
    correctness,
    version = "1.100.0",
    short_description = "Disallow duplicate arguments in `function` definitions.",
);

impl Rule for NoDupeArgs {
    fn run_once(&self, ctx: &LintContext) {
        let functions = || {
            ctx.nodes().iter().filter_map(|node| match node.kind() {
                AstKind::Function(function)
                    if matches!(
                        function.r#type,
                        FunctionType::FunctionDeclaration | FunctionType::FunctionExpression
                    ) =>
                {
                    Some((node.id(), function))
                }
                _ => None,
            })
        };
        if !functions().any(|(_, function)| has_duplicate(function)) {
            return;
        }
        let scopes = ctx.scope_manager();
        for (node, function) in functions() {
            // A nested function that shares the name of a duplicate gets a report too
            for variable in scopes.declared_variables(node) {
                let variable = &scopes.variables[*variable];
                let count = variable
                    .defs
                    .iter()
                    .filter(|def| def.kind == DefinitionKind::Parameter)
                    .count();
                if count >= 2 {
                    let end = function
                        .return_type
                        .as_ref()
                        .map_or(function.params.span.end, |return_type| return_type.span.end);
                    ctx.diagnostic(
                        OxcDiagnostic::warn(format!("Duplicate param '{}'.", variable.name))
                            .with_label(Span::new(function.params.span.start, end)),
                    );
                }
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoDupeArgs>();
}
