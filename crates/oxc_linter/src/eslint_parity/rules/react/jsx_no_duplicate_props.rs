use cow_utils::CowUtils;
use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{JSXAttributeItem, JSXAttributeName},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct JsxNoDuplicateProps(Config);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Config {
    /// Also treat names that differ only in case as the same.
    ignore_case: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a prop that appears twice in one tag.
    ///
    /// ### Why is this bad?
    ///
    /// Only the last value counts, so the others are dead code.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <Hello name="John" name="John" />;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <Hello firstname="John" lastname="Doe" />;
    /// ```
    JsxNoDuplicateProps,
    react,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow duplicate props in JSX.",
);

impl Rule for JsxNoDuplicateProps {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        if element.attributes.len() < 2 {
            return;
        }
        let mut seen = FxHashSet::default();
        for item in &element.attributes {
            let JSXAttributeItem::Attribute(attribute) = item else { continue };
            let JSXAttributeName::Identifier(name) = &attribute.name else { continue };
            let name = if self.0.ignore_case {
                name.name.as_str().cow_to_lowercase()
            } else {
                name.name.as_str().into()
            };
            // The original keeps the names as keys of an object, where this one does not stick
            if name == "__proto__" {
                continue;
            }
            if !seen.insert(name) {
                ctx.diagnostic(
                    OxcDiagnostic::warn("No duplicate props allowed").with_label(attribute.span),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxNoDuplicateProps>();
}
