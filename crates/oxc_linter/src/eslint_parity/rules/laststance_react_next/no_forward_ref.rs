use oxc_ast::{
    AstKind,
    ast::{ChainElement, Expression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode, context::LintContext,
    eslint_parity::utils::laststance_react_next::is_react_19_or_later, rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoForwardRef;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `forwardRef`. It only runs if `settings['react-x'].version` is 19 or later,
    /// which is the default.
    ///
    /// ### Why is this bad?
    ///
    /// React 19 passes `ref` as a normal prop, so the wrapper is not needed.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// const Input = forwardRef((props, ref) => <input ref={ref} />);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// const Input = ({ ref }) => <input ref={ref} />;
    /// ```
    NoForwardRef,
    laststance_react_next,
    restriction,
    version = "1.100.0",
    short_description = "Disallow `forwardRef` in favor of passing `ref` as a prop.",
);

impl Rule for NoForwardRef {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::CallExpression(call) = node.kind() else { return };
        let is_forward_ref = match call.callee.without_parentheses() {
            Expression::Identifier(callee) => callee.name == "forwardRef",
            Expression::StaticMemberExpression(member) => member.property.name == "forwardRef",
            // `(React?.forwardRef)(x)`
            Expression::ChainExpression(chain) => matches!(
                &chain.expression,
                ChainElement::StaticMemberExpression(member) if member.property.name == "forwardRef"
            ),
            _ => false,
        };
        // The original skips files that never spell the name, even if a `\u` escape does
        if !is_forward_ref
            || !ctx.source_text().contains("forwardRef")
            || !is_react_19_or_later(ctx)
        {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn(
                "In React 19, 'forwardRef' is no longer necessary. Pass 'ref' as a prop instead.",
            )
            .with_label(function_id(node.id(), ctx).unwrap_or(call.span)),
        );
    }
}

/// `getFunctionId`: the name that the call is assigned to, seen from its parent.
fn function_id(node_id: NodeId, ctx: &LintContext<'_>) -> Option<Span> {
    let nodes = ctx.nodes();
    // ESTree has no parentheses, so look for the first ancestor that is not one
    let mut child = nodes.kind(node_id).span();
    let mut parent_id = nodes.parent_id(node_id);
    while let AstKind::ParenthesizedExpression(parentheses) = nodes.kind(parent_id) {
        child = parentheses.span;
        parent_id = nodes.parent_id(parent_id);
    }
    // A name with a type annotation includes it in ESTree
    let annotated = |name: Span, annotation: Option<Span>| {
        annotation.map_or(name, |annotation| name.merge(annotation))
    };
    match nodes.kind(parent_id) {
        AstKind::VariableDeclarator(parent) => {
            (parent.init.as_ref()?.span() == child).then(|| {
                annotated(parent.id.span(), parent.type_annotation.as_ref().map(|it| it.span))
            })
        }
        AstKind::AssignmentExpression(parent) => {
            (parent.operator.is_assign() && parent.right.span() == child)
                .then(|| parent.left.span())
        }
        AstKind::ObjectProperty(parent) => {
            (!parent.key.is_computed() && parent.value.span() == child)
                .then(|| parent.key.span())
        }
        AstKind::PropertyDefinition(parent) => {
            (parent.value.as_ref()?.span() == child).then(|| parent.key.span())
        }
        AstKind::FormalParameter(parent) => {
            (parent.initializer.as_ref()?.span() == child).then(|| {
                annotated(parent.pattern.span(), parent.type_annotation.as_ref().map(|it| it.span))
            })
        }
        AstKind::AssignmentPattern(parent) => {
            (parent.right.span() == child).then(|| parent.left.span())
        }
        AstKind::AssignmentTargetWithDefault(parent) => {
            (parent.init.span() == child).then(|| parent.binding.span())
        }
        AstKind::AssignmentTargetPropertyIdentifier(parent) => {
            (parent.init.as_ref()?.span() == child).then(|| parent.binding.span)
        }
        AstKind::TSAsExpression(_)
        | AstKind::TSTypeAssertion(_)
        | AstKind::TSNonNullExpression(_)
        | AstKind::TSSatisfiesExpression(_) => function_id(parent_id, ctx),
        _ => None,
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoForwardRef>();
}
