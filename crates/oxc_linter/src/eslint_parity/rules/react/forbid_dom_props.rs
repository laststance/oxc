use oxc_ast::AstType;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    context::{ContextHost, LintContext},
    eslint_parity::utils::react::{Kind, Node, fill_placeholders, starts_with_lower_case},
    rule::{DefaultRuleConfig, Rule},
};

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows some props on DOM elements.
    ///
    /// The option `forbid` lists them. An entry is a name, or an object that also has the elements and a message. Without options the rule reports nothing.
    ///
    /// ### Why is this bad?
    ///
    /// A project can have its own rules for elements. An example is a project that has no `id` attributes, because an `id` may only be there once on a page.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule with `{ "forbid": ["id"] }`:
    /// ```jsx
    /// const element = <div id="foo" />;
    /// ```
    ///
    /// Examples of **correct** code for this rule with `{ "forbid": ["id"] }`:
    /// ```jsx
    /// const component = <Hello id="foo" />;
    /// const element = <div className="foo" />;
    /// ```
    ForbidDomProps,
    react,
    restriction,
    config = ForbidDomPropsConfig,
    version = "1.100.0",
    short_description = "Disallow certain props on DOM elements.",
);

#[derive(Debug, Default, Clone, Deserialize)]
pub struct ForbidDomProps(Box<ForbidDomPropsConfig>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct ForbidDomPropsConfig {
    /// Props that DOM elements may not have.
    forbid: Vec<ForbidItem>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
enum ForbidItem {
    /// Name of a prop.
    Name(String),
    Options(ForbidOptions),
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
struct ForbidOptions {
    /// Name of the prop.
    prop_name: Option<String>,
    /// Elements that may not have the prop. Without it, no element may.
    disallowed_for: Option<Vec<String>>,
    /// Message in place of the default one. `{{prop}}` stands for the name of the prop.
    message: Option<String>,
}

impl ForbidItem {
    fn prop_name(&self) -> Option<&str> {
        match self {
            Self::Name(name) => Some(name),
            Self::Options(options) => options.prop_name.as_deref(),
        }
    }

    fn is_forbidden_on(&self, tag: &str) -> bool {
        match self {
            Self::Name(_) => true,
            Self::Options(options) => options
                .disallowed_for
                .as_ref()
                .is_none_or(|elements| elements.iter().any(|element| element == tag)),
        }
    }

    fn message(&self) -> Option<&str> {
        match self {
            Self::Name(_) => None,
            Self::Options(options) => {
                options.message.as_deref().filter(|message| !message.is_empty())
            }
        }
    }
}

impl Rule for ForbidDomProps {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        DefaultRuleConfig::<Self>::from_value(value).map(DefaultRuleConfig::into_inner)
    }

    fn should_run(&self, _ctx: &ContextHost) -> bool {
        !self.0.forbid.is_empty()
    }

    fn run_once(&self, ctx: &LintContext) {
        if !ctx.nodes().contains(AstType::JSXAttribute) {
            return;
        }
        for attribute in ctx.react().nodes_of([Kind::JSXAttribute]) {
            let tag = attribute.parent().and_then(|opening| opening.get("name")?.name());
            let Some(tag) = tag.filter(|tag| starts_with_lower_case(tag)) else { continue };
            let Some(prop) = attribute.get("name").and_then(Node::name) else { continue };
            // The last item for a prop counts, as in a `Map`
            let item = self.0.forbid.iter().rfind(|item| item.prop_name() == Some(prop));
            let Some(item) = item.filter(|item| item.is_forbidden_on(tag)) else { continue };
            let message = match item.message() {
                Some(message) => {
                    fill_placeholders(message, |name| (name == "prop").then_some(prop))
                }
                None => format!("Prop \"{prop}\" is forbidden on DOM Nodes"),
            };
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(attribute.span()));
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ForbidDomProps>();
}
