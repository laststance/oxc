use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{estree::estree_span, estree_nodes::is_function},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoEmptyPattern(NoEmptyPatternConfig);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct NoEmptyPatternConfig {
    /// Allow `{}` and `{} = {}` as parameters.
    allow_object_patterns_as_parameters: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows destructuring patterns that name nothing.
    ///
    /// ### Why is this bad?
    ///
    /// `const {a: {}} = foo` creates no variable. It is often a mistyped default value.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const { a: {} } = foo;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const { a = {} } = foo;
    /// ```
    NoEmptyPattern,
    eslint,
    correctness,
    config = NoEmptyPatternConfig,
    version = "1.100.0",
    short_description = "Disallow empty destructuring patterns.",
);

/// Whether the pattern is a parameter, with at most `= {}` behind it.
fn is_parameter<'a>(node: &AstNode<'a>, ctx: &LintContext<'a>) -> bool {
    let parent = ctx.nodes().parent_node(node.id());
    let AstKind::FormalParameter(parameter) = parent.kind() else { return false };
    if parameter.accessibility.is_some() || parameter.readonly || parameter.r#override {
        return false;
    }
    let has_empty_default = parameter.initializer.as_ref().is_none_or(|initializer| {
        matches!(
            initializer.without_parentheses(),
            Expression::ObjectExpression(object) if object.properties.is_empty()
        )
    });
    // `FormalParameters` sits between a parameter and its function
    let parameters = ctx.nodes().parent_node(parent.id());
    has_empty_default && is_function(ctx.nodes().parent_kind(parameters.id()))
}

impl Rule for NoEmptyPattern {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<NoEmptyPatternConfig>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let kind = match node.kind() {
            AstKind::ObjectPattern(pattern)
                if pattern.properties.is_empty() && pattern.rest.is_none() =>
            {
                if self.0.allow_object_patterns_as_parameters && is_parameter(node, ctx) {
                    return;
                }
                "object"
            }
            AstKind::ObjectAssignmentTarget(pattern)
                if pattern.properties.is_empty() && pattern.rest.is_none() =>
            {
                "object"
            }
            AstKind::ArrayPattern(pattern)
                if pattern.elements.is_empty() && pattern.rest.is_none() =>
            {
                "array"
            }
            AstKind::ArrayAssignmentTarget(pattern)
                if pattern.elements.is_empty() && pattern.rest.is_none() =>
            {
                "array"
            }
            _ => return,
        };
        let mut span = estree_span(ctx, node);
        // typescript-estree counts the `?` of `({}?) => 1` into the pattern
        if let AstKind::FormalParameter(parameter) = ctx.nodes().parent_kind(node.id())
            && parameter.optional
            && parameter.type_annotation.is_none()
            && parameter.initializer.is_none()
        {
            span.end = parameter.span.end;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn(format!("Unexpected empty {kind} pattern.")).with_label(span),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoEmptyPattern>();
}
