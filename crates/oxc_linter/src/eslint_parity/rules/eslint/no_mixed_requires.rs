use rustc_hash::FxHashSet;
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
    eslint_parity::utils::estree_nodes::identifier_name,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoMixedRequires {
    grouping: bool,
    allow_call: bool,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum NoMixedRequiresConfig {
    /// Same as `grouping`.
    Grouping(bool),
    Options(Options),
}

#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Options {
    /// Also keep core modules, files, other modules and computed names apart.
    grouping: bool,
    /// Accept `require("a")("b")` as a `require()` call.
    allow_call: bool,
}

impl Default for NoMixedRequiresConfig {
    fn default() -> Self {
        Self::Grouping(false)
    }
}

/// Built-in modules of Node.js 0.12. The original never updated its list.
const BUILTIN_MODULES: [&str; 29] = [
    "assert",
    "buffer",
    "child_process",
    "cluster",
    "crypto",
    "dgram",
    "dns",
    "domain",
    "events",
    "fs",
    "http",
    "https",
    "net",
    "os",
    "path",
    "punycode",
    "querystring",
    "readline",
    "repl",
    "smalloc",
    "stream",
    "string_decoder",
    "tls",
    "tty",
    "url",
    "util",
    "v8",
    "vm",
    "zlib",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum ModuleType {
    Core,
    File,
    Module,
    Computed,
}

fn infer_module_type(expression: &Expression) -> ModuleType {
    let expression = expression.without_parentheses();
    if let Some(member) = expression.as_member_expression() {
        return infer_module_type(member.object());
    }
    let Expression::CallExpression(call) = expression else { return ModuleType::Computed };
    let name = match call.arguments.first().and_then(Argument::as_expression) {
        Some(argument) => match argument.without_parentheses() {
            Expression::StringLiteral(name) => name.value.as_str(),
            _ => return ModuleType::Computed,
        },
        None => return ModuleType::Computed,
    };
    match name {
        Some(name) if BUILTIN_MODULES.contains(&name) => ModuleType::Core,
        Some(name)
            if name.starts_with('/') || name.starts_with("./") || name.starts_with("../") =>
        {
            ModuleType::File
        }
        _ => ModuleType::Module,
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a declaration that mixes `require()` calls with other variables.
    ///
    /// ### Why is this bad?
    ///
    /// A separate declaration for the modules a file loads makes its dependencies easy to find.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// var fs = require("fs"),
    ///   i = 0;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// var fs = require("fs"),
    ///   path = require("path");
    /// var i = 0;
    /// ```
    NoMixedRequires,
    eslint,
    restriction,
    config = NoMixedRequiresConfig,
    version = "1.100.0",
    short_description = "Disallow `require` calls to be mixed with regular variable declarations.",
);

impl Rule for NoMixedRequires {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let config = serde_json::from_value::<DefaultRuleConfig<NoMixedRequiresConfig>>(value)?;
        Ok(match config.into_inner() {
            NoMixedRequiresConfig::Grouping(grouping) => Self { grouping, allow_call: false },
            NoMixedRequiresConfig::Options(Options { grouping, allow_call }) => {
                Self { grouping, allow_call }
            }
        })
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::VariableDeclaration(declaration) = node.kind() else { return };
        let requires = || {
            declaration
                .declarations
                .iter()
                .filter_map(|declarator| declarator.init.as_ref())
                .filter(|init| self.is_require(init))
        };
        let count = requires().count();
        if count == 0 {
            return;
        }
        let message = if count != declaration.declarations.len() {
            "Do not mix 'require' and other declarations."
        } else if self.grouping
            && requires().map(infer_module_type).collect::<FxHashSet<_>>().len() > 1
        {
            "Do not mix core, module, file and computed requires."
        } else {
            return;
        };
        ctx.diagnostic(OxcDiagnostic::warn(message).with_label(declaration.span));
    }
}

impl NoMixedRequires {
    /// Matches `require("a")` and `require("a").b`.
    fn is_require(&self, expression: &Expression) -> bool {
        let expression = expression.without_parentheses();
        if let Some(member) = expression.as_member_expression() {
            return self.is_require(member.object());
        }
        let Expression::CallExpression(call) = expression else { return false };
        identifier_name(&call.callee) == Some("require")
            || (self.allow_call
                && matches!(call.callee.without_parentheses(), Expression::CallExpression(_))
                && self.is_require(&call.callee))
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoMixedRequires>();
}
