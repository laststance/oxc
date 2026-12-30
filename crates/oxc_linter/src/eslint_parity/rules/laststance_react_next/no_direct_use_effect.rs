use oxc_ast::{
    AstKind,
    ast::{ArrowFunctionBody, FunctionBody, FunctionType, Statement},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::laststance_react_next::{
        callee_name, estree_parent, identifier_key, is_custom_hook_name, is_jsx, is_pascal_case,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoDirectUseEffect;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows calling `useEffect` directly inside a React component.
    ///
    /// ### Why is this bad?
    ///
    /// An effect with a name of its own, as a custom hook, says what it is for and can be reused.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function Profile() {
    ///   useEffect(() => syncProfile(), []);
    ///   return <div />;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function useSyncProfile() {
    ///   useEffect(() => syncProfile(), []);
    /// }
    /// ```
    NoDirectUseEffect,
    laststance_react_next,
    restriction,
    version = "1.100.0",
    short_description = "Disallow calling `useEffect` directly inside React components.",
);

impl Rule for NoDirectUseEffect {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::CallExpression(call) = node.kind() else { return };
        if callee_name(&call.callee) != Some("useEffect") {
            return;
        }
        // The nearest function that is a hook or a component decides
        for ancestor in ctx.nodes().ancestors(node.id()) {
            let (own_name, returns_jsx) = match ancestor.kind() {
                AstKind::Function(function)
                    if matches!(
                        function.r#type,
                        FunctionType::FunctionDeclaration | FunctionType::FunctionExpression
                    ) =>
                {
                    (
                        function.id.as_ref().map(|id| id.name.as_str()),
                        function.body.as_deref().is_some_and(body_returns_jsx),
                    )
                }
                AstKind::ArrowFunctionExpression(arrow) => (
                    None,
                    match &arrow.body {
                        ArrowFunctionBody::FunctionBody(body) => body_returns_jsx(body),
                        body => body.as_expression().is_some_and(is_jsx),
                    },
                ),
                _ => continue,
            };
            let name = own_name.or_else(|| {
                let (parent_id, _) = estree_parent(ancestor.id(), ctx);
                match ctx.nodes().kind(parent_id) {
                    AstKind::VariableDeclarator(parent) => {
                        parent.id.get_identifier_name().map(|name| name.as_str())
                    }
                    AstKind::ObjectProperty(parent) => identifier_key(&parent.key),
                    AstKind::ObjectMethodProperty(parent) => identifier_key(&parent.key),
                    AstKind::MethodDefinition(parent) => identifier_key(&parent.key),
                    _ => None,
                }
            });
            if name.is_some_and(is_custom_hook_name) {
                return;
            }
            if name.is_some_and(is_pascal_case) || returns_jsx {
                let component = name.unwrap_or("This component");
                ctx.diagnostic(
                    OxcDiagnostic::warn(format!(
                        "Component \"{component}\" should not call useEffect directly. Extract this effect into a well-named custom hook (e.g., useDataLoader or useSyncProfile)."
                    ))
                    .with_label(call.span),
                );
                return;
            }
        }
    }
}

/// Whether a `return` directly in the body, not inside an `if` or a loop, returns JSX.
fn body_returns_jsx(body: &FunctionBody<'_>) -> bool {
    body.statements.iter().any(|statement| {
        matches!(statement, Statement::ReturnStatement(statement) if statement.argument.as_ref().is_some_and(is_jsx))
    })
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoDirectUseEffect>();
}
