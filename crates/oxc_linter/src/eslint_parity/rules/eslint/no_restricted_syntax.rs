use schemars::JsonSchema;
use serde::Deserialize;

use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        esquery::{EsTree, Selector, serialize},
        estree_nodes::is_module,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
#[expect(clippy::box_collection, reason = "a rule must fit in 16 bytes")]
pub struct NoRestrictedSyntax(Box<Vec<Restriction>>);

#[derive(Debug, Clone)]
struct Restriction {
    selector: Selector,
    message: String,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum RestrictedSyntax {
    /// An ESQuery selector.
    Selector(String),
    WithMessage(SelectorWithMessage),
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SelectorWithMessage {
    /// An ESQuery selector.
    selector: String,
    /// Text of the report.
    #[serde(default)]
    message: String,
}



declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows syntax that a selector describes.
    ///
    /// ### Why is this bad?
    ///
    /// JavaScript has features that a team may not want in its code. A selector works like CSS:
    /// `WithStatement` matches every `with`, and `CallExpression[arguments.length>5]` matches calls
    /// with many arguments. Each match gets a report.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// /* "no-restricted-syntax": ["error", "WithStatement", "FunctionExpression"] */
    /// with (me) {
    ///   dontMess();
    /// }
    ///
    /// var doSomething = function () {};
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// /* "no-restricted-syntax": ["error", "WithStatement", "FunctionExpression"] */
    /// me.dontMess();
    ///
    /// function doSomething() {}
    /// ```
    NoRestrictedSyntax,
    eslint,
    restriction,
    config = Vec<RestrictedSyntax>,
    version = "1.100.0",
    short_description = "Disallow specified syntax.",
);

impl Rule for NoRestrictedSyntax {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let options = serde_json::from_value::<Option<Vec<RestrictedSyntax>>>(value)?;
        let mut restrictions: Vec<Restriction> = vec![];
        for option in options.unwrap_or_default() {
            let (source, message) = match option {
                RestrictedSyntax::Selector(selector) => (selector, String::new()),
                RestrictedSyntax::WithMessage(option) => (option.selector, option.message),
            };
            let selector = Selector::parse(&source).map_err(serde::de::Error::custom)?;
            let message = if message.is_empty() {
                format!("Using '{source}' is not allowed.")
            } else {
                message
            };
            // The last option for a selector wins
            restrictions.retain(|restriction| restriction.selector.source != source);
            restrictions.push(Restriction { selector, message });
        }
        restrictions.sort_by(|a, b| a.selector.compare(&b.selector));
        Ok(Self(Box::new(restrictions)))
    }

    fn run_once(&self, ctx: &LintContext) {
        if self.0.is_empty() {
            return;
        }
        let program = ctx.nodes().program();
        let json = serialize(program);
        let tree = EsTree::new(&json, program, is_module(ctx));
        tree.traverse(&mut |node, is_exit| {
            for Restriction { selector, message } in &*self.0 {
                if selector.is_exit == is_exit && selector.matches(node, &tree) {
                    ctx.diagnostic(
                        OxcDiagnostic::warn(message.clone()).with_label(tree.nodes[node].span),
                    );
                }
            }
        });
        // The original throws here. Without a report, a typing mistake would go unnoticed.
        if let Some((node, name)) = tree.unknown_class.get() {
            ctx.diagnostic(
                OxcDiagnostic::warn(format!("Unknown class name: {name}"))
                    .with_label(tree.nodes[*node].span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoRestrictedSyntax>();
}
