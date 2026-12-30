use std::borrow::Cow;

use cow_utils::CowUtils;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        laststance_react_next::{find_jsx_attribute, react_setting, static_attribute_string},
        variables::scope_of,
    },
    fixer::RuleFixer,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoMissingButtonType;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a `type` attribute on every `button`.
    ///
    /// ### Why is this bad?
    ///
    /// A button without a type submits the form around it, which is rarely what you want.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <button onClick={open}>Open</button>
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <button type="button" onClick={open}>Open</button>
    /// ```
    NoMissingButtonType,
    laststance_react_next,
    correctness,
    suggestion,
    version = "1.100.0",
    short_description = "Require an explicit `type` attribute for `button` elements.",
);

impl Rule for NoMissingButtonType {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        let mut dom_type: Cow<str> = Cow::Owned(element.name.to_string());
        // A component can render a button through its `as` prop
        if *dom_type != *dom_type.cow_to_lowercase() {
            let prop = react_setting(ctx, "polymorphicPropName").unwrap_or("as");
            if let Some(value) = find_jsx_attribute(element, prop, scope_of(node.id(), ctx), ctx)
                .and_then(|attribute| static_attribute_string(attribute, ctx))
            {
                dom_type = value;
            }
        }
        if dom_type != "button"
            || find_jsx_attribute(element, "type", scope_of(node.id(), ctx), ctx).is_some()
        {
            return;
        }
        let fixer = RuleFixer::new(FixKind::Suggestion, ctx);
        ctx.diagnostic_with_suggestions(
            OxcDiagnostic::warn("Missing an explicit type attribute for button.")
                .with_label(element.span),
            ["button", "submit", "reset"].map(|kind| {
                fixer
                    .insert_text_after_range(element.name.span(), format!(" type=\"{kind}\""))
                    .with_message(format!("Add type attribute with value \"{kind}\"."))
            }),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoMissingButtonType>();
}
