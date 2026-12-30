use oxc_ast::{AstKind, ast::FormalParameter};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode, context::LintContext, eslint_parity::utils::estree_nodes::is_function, rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct DefaultParamLast;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires parameters with a default value to come after the required ones.
    ///
    /// ### Why is this bad?
    ///
    /// A caller can only skip a default value at the end of the list. Anywhere else the caller has
    /// to pass `undefined` to get it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// function f(a = 0, b) {}
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// function f(b, a = 0) {}
    /// ```
    DefaultParamLast,
    eslint,
    style,
    version = "1.100.0",
    short_description = "Enforce default parameters to be last.",
);

/// Whether a caller always has to pass the parameter.
fn is_required(parameter: &FormalParameter) -> bool {
    parameter.initializer.is_none() && !parameter.optional
}

/// Span of the parameter in ESTree. Only a parameter property starts at its decorators.
fn reported_span(parameter: &FormalParameter) -> Span {
    let is_property =
        parameter.accessibility.is_some() || parameter.readonly || parameter.r#override;
    if is_property {
        parameter.span
    } else {
        Span::new(parameter.pattern.span().start, parameter.span.end)
    }
}

impl Rule for DefaultParamLast {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if !is_function(node.kind()) {
            return;
        }
        let parameters = match node.kind() {
            AstKind::Function(function) => &function.params,
            AstKind::ArrowFunctionExpression(arrow) => &arrow.params,
            _ => return,
        };
        // A rest parameter is last, so nothing required can come after it
        let mut has_seen_required = false;
        for parameter in parameters.items.iter().rev() {
            if is_required(parameter) {
                has_seen_required = true;
            } else if has_seen_required {
                ctx.diagnostic(
                    OxcDiagnostic::warn("Default parameters should be last.")
                        .with_label(reported_span(parameter)),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<DefaultParamLast>();
}
