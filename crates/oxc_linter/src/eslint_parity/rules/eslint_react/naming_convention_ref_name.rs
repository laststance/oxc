use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::eslint_react::{
        Settings, callee_name, climb_type_expressions, naming_target,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NamingConventionRefName;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires names that hold a `useRef` result to be `ref` or end with `Ref`.
    ///
    /// ### Why is this bad?
    ///
    /// The suffix tells readers that the value lives in `.current` and does not re-render.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const count = useRef(0);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const countRef = useRef(0);
    /// ```
    NamingConventionRefName,
    eslint_react,
    style,
    version = "1.100.0",
    short_description = "Require `useRef` names to end with `Ref`.",
);

impl Rule for NamingConventionRefName {
    fn run_once(&self, ctx: &LintContext) {
        let settings = Settings::from_context(ctx);
        let additional_ref_hooks = settings.additional_ref_hooks.matcher();
        for node in ctx.nodes() {
            let AstKind::CallExpression(call) = node.kind() else { continue };
            let is_ref_hook = callee_name(&call.callee)
                .is_some_and(|name| name == "useRef" || additional_ref_hooks.is_match(name));
            if is_ref_hook {
                check(node.kind(), ctx);
            }
        }
    }
}

fn check<'a>(call: AstKind<'a>, ctx: &LintContext<'a>) {
    // `useRef(0).current` names no ref
    if climb_type_expressions(call, ctx).1.as_member_expression_kind().is_some() {
        return;
    }
    let Some((span, name)) = naming_target(call, ctx) else { return };
    if name.ends_with("Ref") || name == "ref" {
        return;
    }
    ctx.diagnostic(
        OxcDiagnostic::warn("A ref identifier must be named 'ref' or ending in 'Ref'.")
            .with_label(span),
    );
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NamingConventionRefName>();
}
