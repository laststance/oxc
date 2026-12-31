use lazy_regex::regex_is_match;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    context::{ContextHost, LintContext},
    eslint_parity::utils::{react::Kind, react_presence::may_have_elements},
    rule::{DefaultRuleConfig, Rule},
};

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows some elements and components.
    ///
    /// The option `forbid` lists them. An entry is a name, or an object with the name and a message that says what to use. Without options the rule reports nothing.
    ///
    /// ### Why is this bad?
    ///
    /// A project may have a component of its own for an element, such as `<Button>` for `<button>`. A plain element then lacks its styles and behavior.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule with `{ "forbid": ["button"] }`:
    /// ```jsx
    /// const element = <button />;
    /// const call = React.createElement("button");
    /// ```
    ///
    /// Examples of **correct** code for this rule with `{ "forbid": ["button"] }`:
    /// ```jsx
    /// const component = <Button />;
    /// ```
    ForbidElements,
    react,
    restriction,
    config = ForbidElementsConfig,
    version = "1.100.0",
    short_description = "Disallow certain elements.",
);

#[derive(Debug, Default, Clone, Deserialize)]
pub struct ForbidElements(Box<ForbidElementsConfig>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct ForbidElementsConfig {
    /// Elements and components that the code may not use.
    forbid: Vec<ForbidItem>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
enum ForbidItem {
    /// Name of an element or a component, such as `button` or `Layout.Content`.
    Name(String),
    Options(ForbidOptions),
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ForbidOptions {
    /// Name of an element or a component.
    element: String,
    /// Text to add to the report, such as `use <Button> instead`.
    message: Option<String>,
}

impl Rule for ForbidElements {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        DefaultRuleConfig::<Self>::from_value(value).map(DefaultRuleConfig::into_inner)
    }

    fn should_run(&self, _ctx: &ContextHost) -> bool {
        !self.0.forbid.is_empty()
    }

    fn run_once(&self, ctx: &LintContext) {
        if !may_have_elements(ctx) {
            return;
        }
        let react = ctx.react();
        for node in react.nodes_of([Kind::JSXOpeningElement, Kind::CallExpression]) {
            match node.kind() {
                Kind::JSXOpeningElement => {
                    if let Some(name) = node.get("name") {
                        self.check(name.text(), name.span(), ctx);
                    }
                }
                Kind::CallExpression if react.is_create_element(node) => {
                    let Some(argument) = node.nodes("arguments").next() else { continue };
                    let name = match argument.kind() {
                        Kind::Identifier => {
                            argument.name().map(Into::into).filter(|name: &oxc_str::CompactStr| {
                                name.starts_with(|first: char| {
                                    first.is_ascii_uppercase() || first == '_'
                                })
                            })
                        }
                        Kind::Literal => Some(argument.value().to_text())
                            .filter(|name| regex_is_match!("^[a-z][^.]*$", name)),
                        Kind::MemberExpression => Some(argument.text().into()),
                        _ => None,
                    };
                    if let Some(name) = name {
                        self.check(&name, argument.span(), ctx);
                    }
                }
                _ => {}
            }
        }
    }
}

impl ForbidElements {
    /// Reports the element at this place if the options forbid it.
    fn check(&self, element: &str, span: Span, ctx: &LintContext) {
        // The last item for an element counts. `__proto__` never becomes a key of the original's object
        let item = self.0.forbid.iter().rfind(|item| match item {
            ForbidItem::Name(name) => name == element,
            ForbidItem::Options(options) => options.element == element,
        });
        let Some(item) = item.filter(|_| element != "__proto__") else { return };
        let message = match item {
            ForbidItem::Options(ForbidOptions { message: Some(message), .. })
                if !message.is_empty() =>
            {
                format!("<{element}> is forbidden, {message}")
            }
            _ => format!("<{element}> is forbidden"),
        };
        ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ForbidElements>();
}
