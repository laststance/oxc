use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{rules::import::no_namespace::NamespaceImportRule, utils::import::Original},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoNamespace(Box<NamespaceImportRule>);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports `import * as a`.
    ///
    /// ### Why is this bad?
    ///
    /// The import does not say which parts of the module the file needs.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import * as a from "a";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import { b, c } from "a";
    /// ```
    NoNamespace,
    import_x,
    style,
    fix,
    config = NamespaceImportRule,
    version = "1.100.0",
    short_description = "Disallow `import * as a`.",
);

impl Rule for NoNamespace {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        NamespaceImportRule::new(value).map(|rule| Self(Box::new(rule)))
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::ImportX);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoNamespace>();
}
