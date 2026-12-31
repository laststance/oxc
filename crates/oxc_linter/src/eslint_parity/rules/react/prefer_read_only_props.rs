use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{context::LintContext, eslint_parity::utils::react::Kind, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct PreferReadOnlyProps;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires `readonly` for each prop in the TypeScript type of a component.
    ///
    /// ### Why is this bad?
    ///
    /// A component must not change its props. With `readonly`, TypeScript reports code that tries to.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```tsx
    /// type Props = {
    ///   name: string;
    /// };
    /// const Hello = (props: Props) => <div>{props.name}</div>;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```tsx
    /// type Props = {
    ///   readonly name: string;
    /// };
    /// const Hello = (props: Props) => <div>{props.name}</div>;
    /// ```
    PreferReadOnlyProps,
    react,
    style,
    fix = fix,
    version = "1.100.0",
    short_description = "Require `readonly` for props in TypeScript types.",
);

impl Rule for PreferReadOnlyProps {
    fn run_once(&self, ctx: &LintContext) {
        if !ctx.may_have_components() {
            return;
        }
        let react = ctx.react();
        for component in react.components() {
            for (name, prop) in component.declared_prop_types.iter().flatten() {
                let Some(node) = prop.node.map(|node| react.node(node)) else { continue };
                // The original asks the type for its parent, so a prop without a type never passes
                let is_read_only = node.is_true("readonly") && node.get("typeAnnotation").is_some();
                if node.is(Kind::TSPropertySignature) && !is_read_only {
                    ctx.diagnostic_with_fix(
                        OxcDiagnostic::warn(format!("Prop '{name}' should be read-only."))
                            .with_label(node.span()),
                        |fixer| fixer.insert_text_before_range(node.span(), "readonly "),
                    );
                }
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferReadOnlyProps>();
}
