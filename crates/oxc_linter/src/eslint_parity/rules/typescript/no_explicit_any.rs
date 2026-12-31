use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{TSTypeName, TSTypeOperatorOperator},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    fixer::{RuleFix, RuleFixer},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct NoExplicitAny {
    /// Replaces `any` with `unknown` as a fix.
    fix_to_unknown: bool,
    /// Allows `any` in the type of a rest parameter.
    ignore_rest_args: bool,
}

/// Closest node around a node that is not a pair of parentheses around a type.
fn type_parent<'c, 'a>(node: &AstNode<'a>, ctx: &'c LintContext<'a>) -> &'c AstNode<'a> {
    let mut parent = ctx.nodes().parent_node(node.id());
    while matches!(parent.kind(), AstKind::TSParenthesizedType(_)) {
        parent = ctx.nodes().parent_node(parent.id());
    }
    parent
}

/// Whether a node is the rest parameter of a function or of a function type.
fn is_rest_parameter(node: &AstNode) -> bool {
    matches!(node.kind(), AstKind::FormalParameterRest(_))
}

/// Whether `any` is what `ignoreRestArgs` allows: it sits a fixed number of nodes below a rest
/// parameter, as in `...a: any[]` or `...a: readonly any[]`.
fn is_in_rest_type<'a>(node: &AstNode<'a>, ctx: &LintContext<'a>) -> bool {
    let mut around = Vec::with_capacity(4);
    let mut current = node;
    while around.len() < 4 && !matches!(current.kind(), AstKind::Program(_)) {
        current = type_parent(current, ctx);
        around.push(current);
    }
    if around.get(2).is_some_and(|node| is_rest_parameter(node)) {
        return true;
    }
    let is_array_like = |node: &AstNode| match node.kind() {
        AstKind::TSTypeOperator(operator) => operator.operator == TSTypeOperatorOperator::Readonly,
        AstKind::TSTypeReference(reference) => matches!(
            &reference.type_name,
            TSTypeName::IdentifierReference(name)
                if name.name == "Array" || name.name == "ReadonlyArray"
        ),
        _ => false,
    };
    around.get(1).is_some_and(|node| is_array_like(node))
        && around.get(3).is_some_and(|node| is_rest_parameter(node))
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows the `any` type.
    ///
    /// ### Why is this bad?
    ///
    /// `any` turns type checking off for all that touches it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// const age: any = 17;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// const age: number = 17;
    /// ```
    NoExplicitAny,
    typescript,
    restriction,
    fix_suggestion,
    config = NoExplicitAny,
    version = "1.100.0",
    short_description = "Disallow the `any` type.",
);

impl Rule for NoExplicitAny {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::TSAnyKeyword(any) = node.kind() else { return };
        if self.ignore_rest_args && is_in_rest_type(node, ctx) {
            return;
        }
        let parent = type_parent(node, ctx);
        let keyof = match parent.kind() {
            AstKind::TSTypeOperator(operator)
                if operator.operator == TSTypeOperatorOperator::Keyof =>
            {
                Some(operator.span)
            }
            _ => None,
        };
        // A rest parameter needs an array type
        let unknown = if matches!(parent.kind(), AstKind::TSTypeAnnotation(_))
            && is_rest_parameter(ctx.nodes().parent_node(parent.id()))
        {
            "unknown[]"
        } else {
            "unknown"
        };
        let fix = |kind, span, text: &'static str, message: &'static str| -> RuleFix {
            RuleFixer::new(kind, ctx).replace(span, text).with_message(message)
        };
        let replace_property_key = |kind| {
            keyof.map(|keyof| {
                fix(
                    kind,
                    keyof,
                    "PropertyKey",
                    "Use `PropertyKey` instead, this is more explicit than `keyof any`.",
                )
            })
        };
        let replace_unknown = |kind| {
            fix(
                kind,
                any.span,
                unknown,
                "Use `unknown` instead, this will force you to explicitly, and safely assert the \
                 type is correct.",
            )
        };
        let mut fixes = Vec::with_capacity(3);
        if self.fix_to_unknown {
            fixes.push(
                replace_property_key(crate::fixer::FixKind::SafeFix)
                    .unwrap_or_else(|| replace_unknown(crate::fixer::FixKind::SafeFix)),
            );
        }
        if let Some(suggestion) = replace_property_key(crate::fixer::FixKind::Suggestion) {
            fixes.push(suggestion);
        } else {
            fixes.push(replace_unknown(crate::fixer::FixKind::Suggestion));
            fixes.push(fix(
                crate::fixer::FixKind::Suggestion,
                any.span,
                "never",
                "Use `never` instead, this is useful when instantiating generic type parameters \
                 that you don't need to know the type of.",
            ));
        }
        ctx.diagnostic_with_suggestions(
            OxcDiagnostic::warn("Unexpected any. Specify a different type.").with_label(any.span),
            fixes,
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoExplicitAny>();
}
