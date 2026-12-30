use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::jsx_a11y::{
        element_type, has_label_id, may_contain_child_component, may_have_accessible_label,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct LabelHasAssociatedControl(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    /// Components to check like `label`.
    label_components: Vec<String>,
    /// Attributes that hold the text of a label.
    label_attributes: Vec<String>,
    /// Components that count as a control, as glob patterns.
    control_components: Vec<String>,
    /// How the control has to be tied to the label, `either` by default.
    assert: Option<Assert>,
    /// How many levels of children can hold the label and the control, 2 by default.
    depth: Option<u64>,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
enum Assert {
    HtmlFor,
    Nesting,
    Both,
    Either,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a `<label>` to have a text and a control.
    ///
    /// ### Why is this bad?
    ///
    /// A screen reader cannot tell which field a lone label is for.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <label>Name</label>
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <label>Name<input /></label>
    /// ```
    LabelHasAssociatedControl,
    jsx_a11y,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Require labels to have a control.",
);

const CONTROLS: [&str; 6] = ["input", "meter", "output", "progress", "select", "textarea"];

impl Rule for LabelHasAssociatedControl {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXElement(label) = node.kind() else { return };
        let element = &label.opening_element;
        if !element_type(element, ctx)
            .is_some_and(|name| name == "label" || self.0.label_components.contains(&name))
        {
            return;
        }
        let controls: Vec<String> = CONTROLS
            .iter()
            .map(ToString::to_string)
            .chain(self.0.control_components.iter().cloned())
            .collect();
        let depth = self.0.depth.unwrap_or(2).min(25);
        let report = |message: &'static str| {
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(element.span));
        };
        if !may_have_accessible_label(label, depth, &self.0.label_attributes, &controls, ctx) {
            return report("A form label must have accessible text.");
        }
        let has_id = has_label_id(element, ctx);
        let has_nested = || {
            controls.iter().any(|control| may_contain_child_component(label, control, depth, ctx))
        };
        let is_tied = match self.0.assert.unwrap_or(Assert::Either) {
            Assert::HtmlFor => has_id,
            Assert::Nesting => has_nested(),
            Assert::Both => has_id && has_nested(),
            Assert::Either => has_id || has_nested(),
        };
        if !is_tied {
            report("A form label must be associated with a control.");
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<LabelHasAssociatedControl>();
}
