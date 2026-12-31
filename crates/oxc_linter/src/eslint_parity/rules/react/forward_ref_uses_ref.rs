use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        react::{Kind, Node},
        react_presence::may_name,
    },
    fixer::{RuleFix, RuleFixer},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct ForwardRefUsesRef;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a `ref` parameter in a component that `forwardRef` wraps.
    ///
    /// ### Why is this bad?
    ///
    /// `forwardRef` only serves to hand a ref on. A component without the parameter drops the ref, so either the parameter or `forwardRef` is a mistake.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// const Component = React.forwardRef((props) => <div />);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// const Component = React.forwardRef((props, ref) => <div ref={ref} />);
    /// ```
    ForwardRefUsesRef,
    react,
    correctness,
    tokens,
    suggestion,
    version = "1.100.0",
    short_description = "Require a `ref` parameter in `forwardRef` components.",
);

impl Rule for ForwardRefUsesRef {
    fn run_once(&self, ctx: &LintContext) {
        if !may_name("forwardRef", ctx) {
            return;
        }
        for function in
            ctx.react().nodes_of([Kind::FunctionExpression, Kind::ArrowFunctionExpression])
        {
            let Some(call) = function.parent().filter(|parent| is_forward_ref_call(*parent)) else {
                continue;
            };
            let mut parameters = function.nodes("params");
            let (Some(parameter), None) = (parameters.next(), parameters.next()) else { continue };
            ctx.diagnostic_with_suggestions(
                OxcDiagnostic::warn(
                    "forwardRef is used with this component but no ref parameter is set",
                )
                .with_label(function.span()),
                [
                    add_parameter(function, parameter, ctx),
                    RuleFixer::new(FixKind::Suggestion, ctx)
                        .replace(call.span(), function.text().to_string())
                        .with_message("Remove forwardRef wrapper"),
                ],
            );
        }
    }
}

/// Whether the node calls `forwardRef` or `a.forwardRef`.
fn is_forward_ref_call(call: Node) -> bool {
    let is_forward_ref =
        |node: Node| node.is(Kind::Identifier) && node.name() == Some("forwardRef");
    call.is(Kind::CallExpression)
        && call.get("callee").is_some_and(|callee| {
            is_forward_ref(callee)
                || (callee.is(Kind::MemberExpression)
                    && callee.get("property").is_some_and(is_forward_ref))
        })
}

/// Adds `ref` after the only parameter, with parentheses if `props => {}` has none.
fn add_parameter(function: Node, parameter: Node, ctx: &LintContext) -> RuleFix {
    let source_code = ctx.source_code();
    let span = parameter.span();
    let is_parenthesized =
        [source_code.token_before(span.start), source_code.token_after(span.end)]
            .map(|token| token.map(|token| source_code.value(token)))
            == [Some("("), Some(")")];
    let needs_parentheses = function.is(Kind::ArrowFunctionExpression) && !is_parenthesized;
    let fixer = RuleFixer::new(FixKind::Suggestion, ctx).for_multifix();
    let mut fix = fixer.new_fix_with_capacity(2);
    if needs_parentheses {
        fix.push(fixer.insert_text_before_range(span, "("));
    }
    fix.push(
        fixer.insert_text_after_range(span, if needs_parentheses { ", ref)" } else { ", ref" }),
    );
    fix.with_message("Add a ref parameter")
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ForwardRefUsesRef>();
}
