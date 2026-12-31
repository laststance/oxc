use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{Expression, JSXAttribute, JSXAttributeName, JSXAttributeValue},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::utils::react::{Kind, react_version},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoStringRefs(Config);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Config {
    /// Also report template literals as the value of `ref`.
    no_template_literals: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows string refs and `this.refs`.
    ///
    /// ### Why is this bad?
    ///
    /// String refs are deprecated, and React can remove them.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <div ref="hello">Hello</div>;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <div ref={c => this.hello = c}>Hello</div>;
    /// ```
    NoStringRefs,
    react,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow string refs.",
);

/// Whether the node reads or writes `this.refs`, in one of the ways that ESTree calls a member
/// with a name.
fn this_refs(node: AstKind) -> Option<Span> {
    let (object, name, span) = match node {
        AstKind::StaticMemberExpression(member) => {
            (&member.object, member.property.name.as_str(), member.span)
        }
        AstKind::ComputedMemberExpression(member) => {
            match member.expression.without_parentheses() {
                Expression::Identifier(property) => {
                    (&member.object, property.name.as_str(), member.span)
                }
                _ => return None,
            }
        }
        AstKind::PrivateFieldExpression(member) => {
            (&member.object, member.field.name.as_str(), member.span)
        }
        _ => return None,
    };
    (name == "refs" && matches!(object.without_parentheses(), Expression::ThisExpression(_)))
        .then_some(span)
}

impl NoStringRefs {
    /// Whether the attribute is a `ref` with a string.
    fn is_string_ref(&self, attribute: &JSXAttribute) -> bool {
        let is_ref = matches!(
            &attribute.name,
            JSXAttributeName::Identifier(name) if name.name == "ref"
        );
        is_ref
            && match &attribute.value {
                Some(JSXAttributeValue::StringLiteral(_)) => true,
                Some(JSXAttributeValue::ExpressionContainer(container)) => {
                    match container.expression.as_expression().map(Expression::without_parentheses)
                    {
                        Some(Expression::StringLiteral(_)) => true,
                        Some(Expression::TemplateLiteral(_)) => self.0.no_template_literals,
                        _ => false,
                    }
                }
                _ => false,
            }
    }
}

impl Rule for NoStringRefs {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        let mut members = FxHashSet::default();
        for node in ctx.nodes() {
            if let AstKind::JSXAttribute(attribute) = node.kind() {
                if self.is_string_ref(attribute) {
                    ctx.diagnostic(
                        OxcDiagnostic::warn(
                            "Using string literals in ref attributes is deprecated.",
                        )
                        .with_label(attribute.span),
                    );
                }
            } else if let Some(span) = this_refs(node.kind()) {
                members.insert(span);
            }
        }
        // `this.refs` is writable from React 18.3 on
        if members.is_empty() || react_version(ctx) >= (18, 3, 0) {
            return;
        }
        let react = ctx.react();
        for node in react.nodes().filter(|node| node.is(Kind::MemberExpression)) {
            if members.contains(&node.span())
                && (react.parent_es6_component(node).is_some()
                    || react.parent_es5_component(node).is_some())
            {
                ctx.diagnostic(
                    OxcDiagnostic::warn("Using this.refs is deprecated.").with_label(node.span()),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoStringRefs>();
}
