use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        jsx_a11y::{Attributes, NoOptions, Value, element_type},
        jsx_a11y_data::{ROLE_ELEMENTS, Schema},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct PreferTagOverRole;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Asks for the HTML element that has a role instead of a `role` attribute.
    ///
    /// ### Why is this bad?
    ///
    /// The element works on more devices than an attribute on a `div`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <div role="button" />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <button />
    /// ```
    PreferTagOverRole,
    jsx_a11y,
    correctness,
    config = NoOptions,
    version = "1.100.0",
    short_description = "Prefer HTML elements over roles.",
);

impl Rule for PreferTagOverRole {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        // The original throws on a value that has no `lastIndexOf`
        let Value::String(value) = Attributes::new(&element.attributes, ctx).value("role") else {
            return;
        };
        // The last of several roles counts
        let role = value.rsplit(' ').next().unwrap_or_default();
        let Some((_, tags)) = ROLE_ELEMENTS.iter().find(|(name, _)| *name == role) else { return };
        let element_type = element_type(element, ctx);
        if tags.iter().any(|tag| Some(tag.name) == element_type.as_deref()) {
            return;
        }
        let formatted: Vec<String> = tags.iter().map(format_tag).collect();
        let tag = match formatted.split_last() {
            Some((only, [])) => only.clone(),
            Some((last, others)) => format!("{}, or {last}", others.join(", ")),
            None => return,
        };
        ctx.diagnostic(
            OxcDiagnostic::warn(format!(
                "Use {tag} instead of the \"{role}\" role to ensure accessibility across all devices."
            ))
            .with_label(element.span),
        );
    }
}

/// `formatTag`, which names the first attribute only.
fn format_tag(tag: &Schema) -> String {
    let Some(&(name, value)) = tag.attributes.first() else { return format!("<{}>", tag.name) };
    let value = match value {
        Some(value) if !value.is_empty() => format!("\"{value}\""),
        _ => "...".to_string(),
    };
    format!("<{} {name}={value}>", tag.name)
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferTagOverRole>();
}
