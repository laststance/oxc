use rustc_hash::FxHashMap;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{Argument, Expression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{
        source_code::is_whitespace,
        utils::{estree_nodes::identifier_name, node_ignore::NodeIgnore},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoRestrictedModules(Box<Restrictions>);

#[derive(Debug, Default, Clone)]
struct Restrictions {
    /// Name of each module, with the text to add to the message.
    paths: FxHashMap<String, Option<String>>,
    patterns: NodeIgnore,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum NoRestrictedModulesConfig {
    Path(RestrictedPath),
    Groups(RestrictedGroups),
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum RestrictedPath {
    /// Name of a module.
    Name(String),
    WithMessage(PathWithMessage),
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PathWithMessage {
    /// Name of a module.
    name: String,
    /// Text to add to the message.
    #[serde(default)]
    message: Option<String>,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct RestrictedGroups {
    /// Modules that may not be loaded.
    paths: Vec<RestrictedPath>,
    /// Patterns in the style of `.gitignore`.
    patterns: Vec<String>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows some modules in `require()` calls.
    ///
    /// ### Why is this bad?
    ///
    /// A project can have a reason to avoid a module. For example, a browser cannot load `fs`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// /* "no-restricted-modules": ["error", "fs", "cluster"] */
    /// var fs = require("fs");
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// /* "no-restricted-modules": ["error", "fs", "cluster"] */
    /// var crypto = require("crypto");
    /// ```
    NoRestrictedModules,
    eslint,
    restriction,
    config = NoRestrictedModulesConfig,
    version = "1.100.0",
    short_description = "Disallow specified modules when loaded by `require`.",
);

impl Rule for NoRestrictedModules {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let options = serde_json::from_value::<Option<Vec<NoRestrictedModulesConfig>>>(value)?;
        let mut paths = vec![];
        let mut patterns = vec![];
        for option in options.unwrap_or_default() {
            match option {
                NoRestrictedModulesConfig::Path(path) => paths.push(path),
                NoRestrictedModulesConfig::Groups(groups) => {
                    paths = groups.paths;
                    patterns = groups.patterns;
                    // The original reads no other option after the object
                    break;
                }
            }
        }
        let paths = paths
            .into_iter()
            .map(|path| match path {
                RestrictedPath::Name(name) => (name, None),
                RestrictedPath::WithMessage(path) => (path.name, path.message),
            })
            .collect();
        let patterns = NodeIgnore::new(&patterns).map_err(serde::de::Error::custom)?;
        Ok(Self(Box::new(Restrictions { paths, patterns })))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::CallExpression(call) = node.kind() else { return };
        if identifier_name(&call.callee) != Some("require") {
            return;
        }
        let Some(argument) = call.arguments.first().and_then(Argument::as_expression) else {
            return;
        };
        let name = match argument.without_parentheses() {
            Expression::StringLiteral(literal) => literal.value.as_str(),
            Expression::TemplateLiteral(literal) => {
                literal.single_quasi().and_then(|value| value.as_str())
            }
            _ => None,
        };
        let Some(name) = name.map(|name| name.trim_matches(is_whitespace)) else { return };
        if name.is_empty() {
            return;
        }
        if let Some(message) = self.0.paths.get(name) {
            let mut text = format!("'{name}' module is restricted from being used.");
            if let Some(message) = message.as_ref().filter(|message| !message.is_empty()) {
                text = format!("{text} {message}");
            }
            ctx.diagnostic(OxcDiagnostic::warn(text).with_label(call.span));
        }
        if !self.0.patterns.is_empty() && self.0.patterns.ignores(name) {
            ctx.diagnostic(
                OxcDiagnostic::warn(format!(
                    "'{name}' module is restricted from being used by a pattern."
                ))
                .with_label(call.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoRestrictedModules>();
}
