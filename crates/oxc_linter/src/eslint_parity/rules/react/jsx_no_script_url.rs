use rustc_hash::FxHashMap;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;

use oxc_ast::{
    AstKind,
    ast::{JSXAttributeName, JSXAttributeValue, JSXElementName},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        jsx_a11y::decode_jsx,
        react_jsx::{link_components, string_value},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct JsxNoScriptUrl(Box<Config>);

#[derive(Debug, Default, Clone)]
struct Config {
    /// Components and their link props, which a list as the first option names.
    components: Vec<Component>,
    include_from_settings: bool,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Component {
    name: String,
    props: Vec<String>,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase")]
struct Options {
    /// Also check the components of `settings.linkComponents`.
    include_from_settings: bool,
}

/// The first option, a list of components or the object.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
enum Argument {
    Components(Vec<Component>),
    Options(Options),
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `javascript:` URLs in links.
    ///
    /// ### Why is this bad?
    ///
    /// Such a URL runs code, which is a way for injected data to do so too.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <a href="javascript:void(0)">Go</a>;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <a href="/go">Go</a>;
    /// ```
    JsxNoScriptUrl,
    react,
    correctness,
    config = Argument,
    version = "1.100.0",
    short_description = "Disallow `javascript:` URLs.",
);

/// Whether a URL starts with `javascript:`. Spaces and control characters may come first, and
/// tabs and line breaks may split the word, as browsers allow.
fn is_script_url(url: &str) -> bool {
    let mut chars = url.trim_start_matches(|char: char| char <= ' ').chars();
    "javascript:".chars().enumerate().all(|(index, expected)| {
        let found = chars.find(|char| index == 0 || !matches!(char, '\r' | '\n' | '\t'));
        found.is_some_and(|found| found.eq_ignore_ascii_case(&expected))
    })
}

impl Rule for JsxNoScriptUrl {
    fn from_configuration(value: Value) -> Result<Self, serde_json::Error> {
        let argument = |index: usize| {
            value.get(index).map(|option| serde_json::from_value::<Argument>(option.clone()))
        };
        let mut config = Config::default();
        match argument(0).transpose()? {
            Some(Argument::Components(components)) => {
                config.components = components;
                if let Some(Argument::Options(options)) = argument(1).transpose()? {
                    config.include_from_settings = options.include_from_settings;
                }
            }
            Some(Argument::Options(options)) => {
                config.include_from_settings = options.include_from_settings;
            }
            None => {}
        }
        Ok(Self(Box::new(config)))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXAttribute(attribute) = node.kind() else { return };
        let Some(JSXAttributeValue::StringLiteral(url)) = &attribute.value else { return };
        if !is_script_url(&decode_jsx(&string_value(url.value))) {
            return;
        }
        let JSXAttributeName::Identifier(name) = &attribute.name else { return };
        let AstKind::JSXOpeningElement(element) = ctx.nodes().parent_kind(node.id()) else {
            return;
        };
        let element = match &element.name {
            JSXElementName::Identifier(name) => name.name.as_str(),
            JSXElementName::IdentifierReference(name) => name.name.as_str(),
            JSXElementName::ThisExpression(_) => "this",
            _ => return,
        };
        let mut components: FxHashMap<String, Vec<String>> =
            link_components(ctx, self.0.include_from_settings);
        for component in &self.0.components {
            components.insert(component.name.clone(), component.props.clone());
        }
        if components
            .get(element)
            .is_some_and(|props| props.iter().any(|prop| prop == name.name.as_str()))
        {
            ctx.diagnostic(
                OxcDiagnostic::warn(
                    "A future version of React will block javascript: URLs as a security precaution. Use event handlers instead if you can. If you need to generate unsafe HTML, try using dangerouslySetInnerHTML instead.",
                )
                .with_label(attribute.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxNoScriptUrl>();
}
