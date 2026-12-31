use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        react::{Kind, Node},
        react_presence::may_have_elements,
    },
    rule::{DefaultRuleConfig, Rule},
};

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires `onChange` or `readOnly` on an `input` that has `checked`, and disallows `checked` together with `defaultChecked`.
    ///
    /// Each of the two checks has an option that turns it off.
    ///
    /// ### Why is this bad?
    ///
    /// React keeps an input with `checked` at that value. Without `onChange` the user cannot change it, and React warns about it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// const missing = <input type="checkbox" checked />;
    /// const both = <input type="checkbox" checked defaultChecked onChange={onChange} />;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// const changes = <input type="checkbox" checked onChange={onChange} />;
    /// const fixed = <input type="checkbox" checked readOnly />;
    /// ```
    CheckedRequiresOnchangeOrReadonly,
    react,
    pedantic,
    config = CheckedRequiresOnchangeOrReadonly,
    version = "1.100.0",
    short_description = "Require `onChange` or `readOnly` on an `input` that has `checked`.",
);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct CheckedRequiresOnchangeOrReadonly {
    /// Whether `checked` may stand without `onChange` and `readOnly`.
    ignore_missing_properties: bool,
    /// Whether `checked` and `defaultChecked` may stand together.
    ignore_exclusive_checked_attribute: bool,
}

impl Rule for CheckedRequiresOnchangeOrReadonly {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        DefaultRuleConfig::<Self>::from_value(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        if !may_have_elements(ctx) {
            return;
        }
        let react = ctx.react();
        for node in react.nodes_of([Kind::JSXOpeningElement, Kind::CallExpression]) {
            match node.kind() {
                Kind::JSXOpeningElement => {
                    if node.get("name").and_then(Node::name) == Some("input") {
                        self.check(node, &names(node, "attributes", "name"), ctx);
                    }
                }
                Kind::CallExpression if react.is_create_element(node) => {
                    let mut arguments = node.nodes("arguments");
                    let is_input = arguments.next().is_some_and(|tag| {
                        tag.is(Kind::Literal) && tag.value().as_str() == Some("input")
                    });
                    if let Some(props) = arguments.next()
                        && is_input
                        && props.is(Kind::ObjectExpression)
                    {
                        self.check(node, &names(props, "properties", "key"), ctx);
                    }
                }
                _ => {}
            }
        }
    }
}

impl CheckedRequiresOnchangeOrReadonly {
    /// Reports an input, given the names of its props.
    fn check(&self, input: Node, names: &[&str], ctx: &LintContext) {
        if !names.contains(&"checked") {
            return;
        }
        let report = |message| {
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(input.span()));
        };
        if !self.ignore_exclusive_checked_attribute && names.contains(&"defaultChecked") {
            report("Use either `checked` or `defaultChecked`, but not both.");
        }
        if !self.ignore_missing_properties
            && !names.contains(&"onChange")
            && !names.contains(&"readOnly")
        {
            report("`checked` should be used with either `onChange` or `readOnly`.");
        }
    }
}

/// Names of attributes or properties. Those without a plain name do not count.
fn names<'c>(owner: Node<'c, '_>, list: &str, field: &str) -> Vec<&'c str> {
    owner.nodes(list).filter_map(|item| item.get(field)?.name()).collect()
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<CheckedRequiresOnchangeOrReadonly>();
}
