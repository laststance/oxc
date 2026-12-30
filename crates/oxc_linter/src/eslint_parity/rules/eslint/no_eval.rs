use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::Span;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ast_utils::is_default_this_binding,
        eslint_b::member_property,
        estree_nodes::{is_expression, is_module, parent},
        scope_manager::{ScopeManager, language_option},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoEval(NoEvalConfig);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct NoEvalConfig {
    /// Only report a direct call of `eval`.
    allow_indirect: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `eval`.
    ///
    /// ### Why is this bad?
    ///
    /// `eval` runs any text as code, which is slow and opens the door to injected code.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const value = eval("obj." + key);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const value = obj[key];
    /// ```
    NoEval,
    eslint,
    restriction,
    config = NoEvalConfig,
    version = "1.100.0",
    short_description = "Disallow the use of `eval()`.",
);

fn report(span: Span, ctx: &LintContext) {
    ctx.diagnostic(OxcDiagnostic::warn("`eval` can be harmful.").with_label(span));
}

/// Whether the identifier is what a call calls.
fn is_callee(identifier: NodeId, ctx: &LintContext) -> bool {
    matches!(
        parent(identifier, ctx).kind(),
        AstKind::CallExpression(call) if is_expression(&call.callee, identifier)
    )
}

/// Reports `eval` that is read, not called.
fn check_reads(ctx: &LintContext) {
    let scopes = ctx.scope_manager();
    let Some(variable) = scopes.variable_in(ScopeManager::GLOBAL, "eval") else { return };
    for reference in &scopes.variables[variable].references {
        let identifier = scopes.references[*reference].identifier;
        if identifier.name == "eval" && !is_callee(identifier.node, ctx) {
            report(identifier.span, ctx);
        }
    }
}

/// Reports `window.eval` and its kin.
fn check_global_object(ctx: &LintContext) {
    let scopes = ctx.scope_manager();
    for name in ["global", "window", "globalThis"] {
        let Some(variable) = scopes.variable_in(ScopeManager::GLOBAL, name) else { continue };
        for reference in &scopes.variables[variable].references {
            let mut node = parent(scopes.references[*reference].identifier.node, ctx);
            // `window.window.eval`
            while member_property(node, ctx).is_some_and(|(property, _)| property == name) {
                node = parent(node.id(), ctx);
            }
            if let Some((property, span)) = member_property(node, ctx)
                && property == "eval"
            {
                report(span, ctx);
            }
        }
    }
}

/// Whether `this` in `this.eval` can be the global object.
fn is_global_this(node: &AstNode, ctx: &LintContext) -> bool {
    let nodes = ctx.nodes();
    let scopes = ctx.scope_manager();
    let is_strict = |id| scopes.scopes[scopes.scope_of(id, ctx)].is_strict;
    let mut child = node.id();
    for around in nodes.ancestors(node.id()) {
        match around.kind() {
            // Classes are strict, so `this` in them is never the global object
            AstKind::StaticBlock(_) => return false,
            // The key of a field runs like the code around the class
            AstKind::PropertyDefinition(property)
                if property.value.as_ref().is_some_and(|value| value.node_id() == child) =>
            {
                return false;
            }
            AstKind::Function(function) if function.body.is_some() => {
                return !is_strict(around.id()) && is_default_this_binding(around, ctx, true);
            }
            _ => child = around.id(),
        }
    }
    let has_global_return = language_option(ctx, "/parserOptions/ecmaFeatures/globalReturn")
        .is_some_and(|value| value == true);
    let is_strict_function = has_global_return && nodes.program().has_use_strict_directive();
    !is_module(ctx) && !is_strict_function
}

impl Rule for NoEval {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<NoEvalConfig>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::CallExpression(call) => {
                let Expression::Identifier(callee) = call.callee.without_parentheses() else {
                    return;
                };
                // `eval?.(code)` is not a direct call
                if callee.name == "eval" && !(self.0.allow_indirect && call.optional) {
                    report(callee.span, ctx);
                }
            }
            AstKind::ThisExpression(_) if !self.0.allow_indirect => {
                let around = parent(node.id(), ctx);
                if let Some((property, span)) = member_property(around, ctx)
                    && property == "eval"
                    && is_global_this(node, ctx)
                {
                    report(span, ctx);
                }
            }
            _ => {}
        }
    }

    fn run_once(&self, ctx: &LintContext) {
        let text = ctx.source_text();
        // `\u` can spell a name too
        if self.0.allow_indirect || (!text.contains("eval") && !text.contains("\\u")) {
            return;
        }
        check_reads(ctx);
        check_global_object(ctx);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoEval>();
}
