use oxc_macros::declare_oxc_lint;
use oxc_react_compiler::ErrorCategory;

use crate::{
    context::LintContext,
    eslint_parity::utils::react_compiler_lint::{CompilerOptions, check},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct IncompatibleLibrary(CompilerOptions);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports libraries whose API does not work with memoization, such as `watch` of `react-hook-form`.
    ///
    /// ### Why is this bad?
    ///
    /// These functions return new data without a new identity. A component that keeps the old result does
    /// not show the new data.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// import { useForm } from "react-hook-form";
    /// function Form() {
    ///   const { watch } = useForm();
    ///   return <p>{watch("name")}</p>;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// import { useForm, useWatch } from "react-hook-form";
    /// function Form() {
    ///   const { control } = useForm();
    ///   const name = useWatch({ control, name: "name" });
    ///   return <p>{name}</p>;
    /// }
    /// ```
    IncompatibleLibrary,
    react,
    correctness,
    config = CompilerOptions,
    version = "1.100.0",
    short_description = "Disallow libraries that are incompatible with memoization.",
);

impl Rule for IncompatibleLibrary {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<CompilerOptions>>(value)
            .map(|options| Self(options.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        check(ctx, ErrorCategory::IncompatibleLibrary, &self.0);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<IncompatibleLibrary>();
}
