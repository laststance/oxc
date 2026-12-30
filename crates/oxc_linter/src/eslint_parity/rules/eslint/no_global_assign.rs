use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::rules::eslint::no_native_reassign::{NoNativeReassign, NoNativeReassignConfig},
    rule::Rule,
};

/// The original is `no-native-reassign` under its new name, with the same message and options.
#[derive(Debug, Default, Clone)]
pub struct NoGlobalAssign(NoNativeReassign);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows assignments to built-in objects and to globals that the config marks as read-only.
    ///
    /// ### Why is this bad?
    ///
    /// A new value for a name such as `Object` or `undefined` breaks all other code that relies on
    /// it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// Object = null;
    /// undefined = 1;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// a = 1;
    /// var b = 1;
    /// b = 2;
    /// ```
    NoGlobalAssign,
    eslint,
    correctness,
    config = NoNativeReassignConfig,
    version = "1.100.0",
    short_description = "Disallow assignments to native objects or read-only global variables.",
);

impl Rule for NoGlobalAssign {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        NoNativeReassign::from_configuration(value).map(Self)
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run_once(ctx);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoGlobalAssign>();
}
