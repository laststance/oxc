use oxc_ast::AstType;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        minimatch::{GlobOptions, Minimatch},
        react::{Kind, Node},
    },
    rule::{DefaultRuleConfig, Rule},
};

/// Globs for the components that the rule checks too.
#[derive(Debug, Default, Clone)]
#[expect(clippy::box_collection, reason = "a rule must fit in 8 bytes")]
pub struct NoDanger(Box<Vec<Minimatch>>);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `dangerouslySetInnerHTML` on DOM elements.
    ///
    /// The option `customComponentNames` has globs for components that the rule checks too, such as `*` for all.
    ///
    /// ### Why is this bad?
    ///
    /// React puts that text into the page as HTML without a check. Text from a user can then run scripts in the page.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// const element = <div dangerouslySetInnerHTML={{ __html: "Hello World" }} />;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// const element = <div>Hello World</div>;
    /// ```
    NoDanger,
    react,
    restriction,
    config = NoDangerConfig,
    version = "1.100.0",
    short_description = "Disallow `dangerouslySetInnerHTML`.",
);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct NoDangerConfig {
    /// Globs for the names of components that the rule checks too.
    custom_component_names: Vec<String>,
}

impl Rule for NoDanger {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let config = DefaultRuleConfig::<NoDangerConfig>::from_value(value)?.into_inner();
        let glob = |name: &String| Minimatch::version_3(name, GlobOptions::default());
        Ok(Self(Box::new(config.custom_component_names.iter().map(glob).collect())))
    }

    fn run_once(&self, ctx: &LintContext) {
        if !ctx.nodes().contains(AstType::JSXAttribute) {
            return;
        }
        for attribute in ctx.react().nodes_of([Kind::JSXAttribute]) {
            if attribute.get("name").and_then(Node::name) != Some("dangerouslySetInnerHTML") {
                continue;
            }
            let Some(tag) = attribute.parent().and_then(|opening| opening.get("name")) else {
                continue;
            };
            // `isDOMComponent` looks at the first letter of the whole name, also for `a.b`
            let is_checked = tag.text().starts_with(|first: char| first.is_ascii_lowercase())
                || tag
                    .tag_name()
                    .is_some_and(|name| self.0.iter().any(|pattern| pattern.matches(&name)));
            if is_checked {
                ctx.diagnostic(
                    OxcDiagnostic::warn("Dangerous property 'dangerouslySetInnerHTML' found")
                        .with_label(attribute.span()),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoDanger>();
}
