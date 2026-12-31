use rustc_hash::FxHashSet;

use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::utils::react::{Kind, react_version},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoRenderReturnValue;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows using what `ReactDOM.render` returns.
    ///
    /// ### Why is this bad?
    ///
    /// The return value is a legacy that React can drop, and async rendering has none.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// const inst = ReactDOM.render(<App />, document.body);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// ReactDOM.render(<App />, document.body);
    /// ```
    NoRenderReturnValue,
    react,
    correctness,
    version = "1.100.0",
    short_description = "Disallow using the return value of `ReactDOM.render`.",
);

/// The object of `x.render`, if the callee reads a `render` property by name.
fn render_object<'a>(callee: &Expression<'a>) -> Option<&'a str> {
    let (object, name) = match callee.without_parentheses() {
        Expression::StaticMemberExpression(member) => {
            (&member.object, member.property.name.as_str())
        }
        Expression::ComputedMemberExpression(member) => {
            match member.expression.without_parentheses() {
                Expression::Identifier(property) => (&member.object, property.name.as_str()),
                _ => return None,
            }
        }
        Expression::PrivateFieldExpression(member) => (&member.object, member.field.name.as_str()),
        _ => return None,
    };
    let Expression::Identifier(object) = object.without_parentheses() else { return None };
    (name == "render").then_some(object.name.as_str())
}

impl Rule for NoRenderReturnValue {
    fn run_once(&self, ctx: &LintContext) {
        let calls: Vec<(Span, &str)> = ctx
            .nodes()
            .iter()
            .filter_map(|node| {
                let AstKind::CallExpression(call) = node.kind() else { return None };
                let object = render_object(&call.callee)?;
                matches!(object, "React" | "ReactDOM").then_some((call.span, object))
            })
            .collect();
        // Reading the version can read files, so only do it for such a call
        if calls.is_empty() {
            return;
        }
        // Which object had `render` depends on the version
        let version = react_version(ctx);
        let is_render_owner = |object: &str| match version {
            (0, 14, _) => true,
            (0, 13, _) => object == "React",
            _ => object == "ReactDOM",
        };
        let calls: FxHashSet<Span> = calls
            .into_iter()
            .filter(|(_, object)| is_render_owner(object))
            .map(|(span, _)| span)
            .collect();
        if calls.is_empty() {
            return;
        }
        let react = ctx.react();
        for node in react.nodes().filter(|node| node.is(Kind::CallExpression)) {
            if !calls.contains(&node.span()) {
                continue;
            }
            let uses_value = node.parent().is_some_and(|parent| {
                matches!(
                    parent.kind(),
                    Kind::VariableDeclarator
                        | Kind::Property
                        | Kind::ReturnStatement
                        | Kind::ArrowFunctionExpression
                        | Kind::AssignmentExpression
                )
            });
            if uses_value
                && let Some(callee) = node.get("callee")
                && let Some(object) = callee.object_name()
            {
                let message = format!("Do not depend on the return value from {object}.render");
                ctx.diagnostic(OxcDiagnostic::warn(message).with_label(callee.span()));
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoRenderReturnValue>();
}
