use std::borrow::Cow;

use oxc_ast::{
    AstKind,
    ast::{
        Expression, JSXAttributeItem, JSXElementName, JSXMemberExpressionObject, JSXOpeningElement,
        ObjectPropertyKind,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::react::starts_with_lower_case,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Mode {
    #[default]
    Enforce,
    Ignore,
}

#[derive(Debug, Default, Clone)]
pub struct JsxPropsNoSpreading(Box<JsxPropsNoSpreadingConfig>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct JsxPropsNoSpreadingConfig {
    /// Whether to check DOM elements.
    html: Mode,
    /// Whether to check components.
    custom: Mode,
    /// Whether to check objects that name all of their properties, such as `{...{ a, b }}`.
    explicit_spread: Mode,
    /// Tags for which `html` and `custom` mean the opposite.
    exceptions: Vec<String>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `{...props}` in JSX tags.
    ///
    /// ### Why is this bad?
    ///
    /// The code does not show which props an element gets. It can get one that it does not know.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// const element = <App {...props} />;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// const element = <App name={props.name} />;
    /// ```
    JsxPropsNoSpreading,
    react,
    style,
    config = JsxPropsNoSpreadingConfig,
    version = "1.100.0",
    short_description = "Disallow JSX prop spreading.",
);

/// The name of a tag. Only the last two parts count, so `a.b.c` is `undefined.c`.
fn tag_name<'a>(name: &JSXElementName<'a>) -> Option<Cow<'a, str>> {
    Some(match name {
        JSXElementName::Identifier(name) => Cow::Borrowed(name.name.as_str()),
        JSXElementName::IdentifierReference(name) => Cow::Borrowed(name.name.as_str()),
        JSXElementName::ThisExpression(_) => Cow::Borrowed("this"),
        JSXElementName::MemberExpression(member) => {
            let object = match &member.object {
                JSXMemberExpressionObject::IdentifierReference(name) => name.name.as_str(),
                JSXMemberExpressionObject::ThisExpression(_) => "this",
                JSXMemberExpressionObject::MemberExpression(_) => "undefined",
            };
            Cow::Owned(format!("{object}.{}", member.property.name))
        }
        JSXElementName::NamespacedName(_) => return None,
    })
}

impl Rule for JsxPropsNoSpreading {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let config =
            DefaultRuleConfig::<JsxPropsNoSpreadingConfig>::from_value(value)?.into_inner();
        Ok(Self(Box::new(config)))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        let mut is_checked = None;
        for item in &element.attributes {
            let JSXAttributeItem::SpreadAttribute(spread) = item else { continue };
            if !*is_checked.get_or_insert_with(|| self.is_checked(element)) {
                return;
            }
            // `{...{ a, b }}` names its props
            if self.0.explicit_spread == Mode::Ignore
                && let Expression::ObjectExpression(object) = spread.argument.without_parentheses()
                && object
                    .properties
                    .iter()
                    .all(|property| !matches!(property, ObjectPropertyKind::SpreadProperty(_)))
            {
                continue;
            }
            ctx.diagnostic(
                OxcDiagnostic::warn("Prop spreading is forbidden").with_label(spread.span),
            );
        }
    }
}

impl JsxPropsNoSpreading {
    fn is_checked(&self, element: &JSXOpeningElement) -> bool {
        // The original has no name for `<a:b />`, so no option concerns it
        let Some(name) = tag_name(&element.name) else { return true };
        let is_exception = self.0.exceptions.iter().any(|exception| *exception == name);
        let is_checked = |mode: Mode| (mode == Mode::Enforce) != is_exception;
        let is_html = starts_with_lower_case(&name);
        // `a.b` counts as both
        let is_custom = !is_html || name.contains('.');
        (!is_html || is_checked(self.0.html)) && (!is_custom || is_checked(self.0.custom))
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxPropsNoSpreading>();
}
