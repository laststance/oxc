use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::react::{Kind, Node, react_version},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoUnsafe(Config);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Config {
    /// Also report the names without the `UNSAFE_` prefix.
    check_aliases: bool,
}

/// Each unsafe method without its prefix, and what replaces it.
const METHODS: [(&str, &str); 3] = [
    ("componentWillMount", "componentDidMount"),
    ("componentWillReceiveProps", "getDerivedStateFromProps"),
    ("componentWillUpdate", "componentDidUpdate"),
];

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows the `UNSAFE_` lifecycle methods, and with `checkAliases` their old names.
    ///
    /// ### Why is this bad?
    ///
    /// They do not work well with async rendering.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// class Foo extends React.Component {
    ///   UNSAFE_componentWillMount() {}
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// class Foo extends React.Component {
    ///   componentDidMount() {}
    /// }
    /// ```
    NoUnsafe,
    react,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow unsafe lifecycle methods.",
);

impl NoUnsafe {
    /// What replaces the method, if the rule reports it.
    fn replacement(&self, method: &str) -> Option<&'static str> {
        let alias = method.strip_prefix("UNSAFE_");
        if alias.is_none() && !self.0.check_aliases {
            return None;
        }
        let name = alias.unwrap_or(method);
        METHODS.iter().find(|(unsafe_name, _)| *unsafe_name == name).map(|(_, new)| *new)
    }
}

impl Rule for NoUnsafe {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        // Finding the components reads the whole file, so only do it if such a name is there
        let has_name = ctx.nodes().iter().any(|node| {
            let name = match node.kind() {
                AstKind::IdentifierName(name) => name.name,
                AstKind::IdentifierReference(name) => name.name,
                AstKind::PrivateIdentifier(name) => name.name,
                _ => return false,
            };
            self.replacement(&name).is_some()
        });
        if !has_name || react_version(ctx) < (16, 3, 0) {
            return;
        }
        let react = ctx.react();
        for node in
            react.nodes_of([Kind::ClassDeclaration, Kind::ClassExpression, Kind::ObjectExpression])
        {
            if !matches!(
                node.kind(),
                Kind::ClassDeclaration | Kind::ClassExpression | Kind::ObjectExpression
            ) || !(react.is_es5_component(node) || react.is_es6_component(node))
            {
                continue;
            }
            for method in node.component_properties().filter_map(Node::key_name) {
                let Some(new_method) = self.replacement(method) else { continue };
                // The original looks the method up again, so it always reports the first one
                let Some(member) =
                    node.component_properties().find(|member| member.key_name() == Some(method))
                else {
                    continue;
                };
                let message = format!(
                    "{method} is unsafe for use in async rendering. Update the component to use {new_method} instead. See https://reactjs.org/blog/2018/03/27/update-on-async-rendering.html."
                );
                ctx.diagnostic(OxcDiagnostic::warn(message).with_label(member.span()));
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnsafe>();
}
