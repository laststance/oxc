use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::jsx_a11y::{element_type, get_prop},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoOnchange;

/// The original takes an object and reads nothing from it.
#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[expect(clippy::empty_structs_with_brackets, reason = "serde reads `{}` only into this form")]
pub struct Config {}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a `select` or `option` with `onChange` to have `onBlur` too.
    ///
    /// ### Why is this bad?
    ///
    /// In some browsers a keyboard user triggers `onChange` while still moving through the
    /// options.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <select onChange={update} />;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <select onBlur={update} />;
    /// ```
    NoOnchange,
    jsx_a11y,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce `onBlur` over `onChange` on select menus.",
);

impl Rule for NoOnchange {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        if !matches!(element_type(element, ctx).as_deref(), Some("select" | "option")) {
            return;
        }
        if get_prop(&element.attributes, "onChange").is_some()
            && get_prop(&element.attributes, "onBlur").is_none()
        {
            ctx.diagnostic(
                OxcDiagnostic::warn("onBlur must be used instead of onchange, unless absolutely necessary and it causes no negative consequences for keyboard only or screen reader users.")
                    .with_label(element.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoOnchange>();
}
