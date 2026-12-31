use oxc_ast::AstType;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        minimatch::{GlobOptions, Minimatch},
        react::{Kind, Node, fill_placeholders, starts_with_lower_case},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Clone)]
#[expect(clippy::box_collection, reason = "a rule must fit in 8 bytes")]
pub struct ForbidComponentProps(Box<Vec<Entry>>);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows some props on components. The defaults are `className` and `style`.
    ///
    /// The option `forbid` lists other props. An entry is a name, or an object that also says for which components the prop is allowed or forbidden.
    ///
    /// ### Why is this bad?
    ///
    /// A component that takes `className` or `style` can get any look from outside. Its own styles then no longer decide how it looks.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// const name = <Hello className="foo" />;
    /// const style = <Hello style={{ color: "red" }} />;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// const plain = <Hello name="Joe" />;
    /// const element = <div className="foo" />;
    /// ```
    ForbidComponentProps,
    react,
    restriction,
    config = ForbidComponentPropsConfig,
    version = "1.100.0",
    short_description = "Disallow certain props on components.",
);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct ForbidComponentPropsConfig {
    /// Props that components may not have. The default is `["className", "style"]`.
    forbid: Option<Vec<ForbidItem>>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
enum ForbidItem {
    /// Name of a prop.
    Name(String),
    Options(Box<ForbidOptions>),
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct ForbidOptions {
    /// Name of the prop.
    prop_name: Option<String>,
    /// Glob for the names of props, in place of `propName`.
    prop_name_pattern: Option<String>,
    /// Components that may have the prop.
    allowed_for: Vec<String>,
    /// Globs for components that may have the prop.
    allowed_for_patterns: Vec<String>,
    /// Components that may not have the prop. All others may.
    disallowed_for: Vec<String>,
    /// Globs for components that may not have the prop. All others may.
    disallowed_for_patterns: Vec<String>,
    /// Message in place of the default one. `{{prop}}` stands for the name of the prop.
    message: Option<String>,
}

/// What the options say about one prop, or about the props of one pattern.
#[derive(Debug, Clone)]
struct Entry {
    /// `propName` or `propNamePattern`.
    key: String,
    pattern: Option<Minimatch>,
    allowed: Tags,
    disallowed: Tags,
    message: Option<String>,
}

/// Tags that an entry names, one by one and with globs.
#[derive(Debug, Default, Clone)]
struct Tags {
    names: Vec<String>,
    patterns: Vec<Minimatch>,
}

impl Tags {
    fn new(names: Vec<String>, patterns: &[String]) -> Self {
        Self { names, patterns: patterns.iter().map(|pattern| glob(pattern)).collect() }
    }

    fn is_empty(&self) -> bool {
        self.names.is_empty() && self.patterns.is_empty()
    }

    fn has(&self, tag: Option<&str>) -> bool {
        tag.is_some_and(|tag| {
            self.names.iter().any(|name| name == tag)
                || self.patterns.iter().any(|pattern| pattern.matches(tag))
        })
    }
}

fn glob(pattern: &str) -> Minimatch {
    Minimatch::version_3(pattern, GlobOptions::default())
}

impl Entry {
    /// Reads one item of `forbid`. An item without a name matches no prop.
    fn new(item: ForbidItem) -> Option<Self> {
        let options = match item {
            ForbidItem::Name(name) => {
                ForbidOptions { prop_name: Some(name), ..ForbidOptions::default() }
            }
            ForbidItem::Options(options) => *options,
        };
        let is_given = |name: &String| !name.is_empty();
        let pattern = options.prop_name_pattern.filter(is_given);
        Some(Self {
            pattern: pattern.as_deref().map(glob),
            key: options.prop_name.filter(is_given).or(pattern)?,
            allowed: Tags::new(options.allowed_for, &options.allowed_for_patterns),
            disallowed: Tags::new(options.disallowed_for, &options.disallowed_for_patterns),
            message: options.message.filter(is_given),
        })
    }

    /// @param `tag` - `None` for a tag such as `a:b`, which equals no name in the options.
    fn is_forbidden(&self, tag: Option<&str>) -> bool {
        if self.disallowed.is_empty() { !self.allowed.has(tag) } else { self.disallowed.has(tag) }
    }
}

impl Default for ForbidComponentProps {
    fn default() -> Self {
        Self::new(ForbidComponentPropsConfig::default())
    }
}

impl Rule for ForbidComponentProps {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        type Config = ForbidComponentPropsConfig;
        DefaultRuleConfig::<Config>::from_value(value).map(|config| Self::new(config.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext) {
        if !ctx.nodes().contains(AstType::JSXAttribute) {
            return;
        }
        for attribute in ctx.react().nodes_of([Kind::JSXAttribute]) {
            let Some(tag) = attribute.parent().and_then(|opening| opening.get("name")) else {
                continue;
            };
            // The last part of `<Layout.Content />` says whether this is a component
            if tag.name().or(tag.property_name()).is_some_and(starts_with_lower_case) {
                continue;
            }
            // A name such as `xlink:href` equals no prop in the options
            let Some(prop) = attribute.get("name").and_then(Node::name) else { continue };
            let Some(entry) = self.entry(prop) else { continue };
            if !entry.is_forbidden(tag.tag_name().as_deref()) {
                continue;
            }
            let message = match &entry.message {
                Some(message) => {
                    fill_placeholders(message, |name| (name == "prop").then_some(prop))
                }
                None => format!("Prop \"{prop}\" is forbidden on Components"),
            };
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(attribute.span()));
        }
    }
}

impl ForbidComponentProps {
    fn new(config: ForbidComponentPropsConfig) -> Self {
        let default = || ["className", "style"].map(|name| ForbidItem::Name(name.into())).into();
        let mut entries: Vec<Entry> = vec![];
        for entry in config.forbid.unwrap_or_else(default).into_iter().filter_map(Entry::new) {
            // A later entry for the same prop takes the place of the first one, as in a `Map`
            match entries.iter_mut().find(|known| known.key == entry.key) {
                Some(known) => *known = entry,
                None => entries.push(entry),
            }
        }
        Self(Box::new(entries))
    }

    /// `getPropOptions`: the entry with this name, or else the first one whose pattern matches.
    fn entry(&self, prop: &str) -> Option<&Entry> {
        self.0.iter().find(|entry| entry.key == prop).or_else(|| {
            self.0
                .iter()
                .find(|entry| entry.pattern.as_ref().is_some_and(|pattern| pattern.matches(prop)))
        })
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ForbidComponentProps>();
}
