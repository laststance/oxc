use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    context::{ContextHost, LintContext},
    eslint_parity::utils::eslint_react::{
        DEFAULT_COMPONENT_DETECTION_HINT, function_components, function_id,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoMissingComponentDisplayName;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a `displayName` for a component without a name inside `memo` or `forwardRef`.
    ///
    /// ### Why is this bad?
    ///
    /// React DevTools and error messages show such a component as `Anonymous`. Give the function a
    /// name, or set `displayName`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// const Button = React.memo(() => <button />);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// const Button = React.memo(function Button() {
    ///   return <button />;
    /// });
    ///
    /// const Link = React.memo(() => <a />);
    /// Link.displayName = "Link";
    /// ```
    NoMissingComponentDisplayName,
    eslint_react,
    style,
    alias = "x-no-missing-component-display-name",
    version = "1.100.0",
    short_description = "Require a `displayName` for anonymous `memo` and `forwardRef` components.",
);

impl Rule for NoMissingComponentDisplayName {
    fn run_once(&self, ctx: &LintContext) {
        for component in function_components(DEFAULT_COMPONENT_DETECTION_HINT, ctx) {
            if !component.has_display_name
                && (component.is_memo || component.is_forward_ref)
                // React uses the name of the function
                && function_id(component.node, ctx).is_none()
            {
                ctx.diagnostic(
                    OxcDiagnostic::warn("Add missing 'displayName' for component.")
                        .with_label(component.node.span()),
                );
            }
        }
    }

    fn should_run(&self, ctx: &ContextHost) -> bool {
        ctx.source_text().contains("memo") || ctx.source_text().contains("forwardRef")
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoMissingComponentDisplayName>();
}
