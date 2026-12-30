use rustc_hash::FxHashSet;

use oxc_ast::{
    AstKind,
    ast::{AssignmentTarget, CallExpression, Expression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    context::LintContext, eslint_parity::utils::laststance_react_next::unchained_callee_name,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoMissingComponentDisplayName;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a `displayName` for a component that `memo` or `forwardRef` wraps without a name.
    ///
    /// ### Why is this bad?
    ///
    /// React DevTools shows such a component as `Anonymous`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// const List = memo(() => <ul />);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// const List = memo(() => <ul />);
    /// List.displayName = "List";
    /// ```
    NoMissingComponentDisplayName,
    laststance_react_next,
    style,
    version = "1.100.0",
    short_description = "Require a `displayName` for components wrapped by `memo` or `forwardRef`.",
);

impl Rule for NoMissingComponentDisplayName {
    fn run_once(&self, ctx: &LintContext) {
        // The original skips files that never spell either name, even if a `\u` escape does
        if !ctx.source_text().contains("memo") && !ctx.source_text().contains("forwardRef") {
            return;
        }
        // The first wrapper of each name, and the names that get a `displayName`
        let mut missing: Vec<(&str, Span)> = Vec::new();
        let mut seen = FxHashSet::default();
        let mut named = FxHashSet::default();
        let mut register = |name, component: Option<Span>| {
            if let Some(span) = component
                && seen.insert(name)
            {
                missing.push((name, span));
            }
        };
        for node in ctx.nodes() {
            match node.kind() {
                AstKind::VariableDeclarator(declarator) => {
                    let Some(name) = declarator.id.get_identifier_name() else { continue };
                    if let Some(Expression::CallExpression(call)) =
                        declarator.init.as_ref().map(Expression::without_parentheses)
                    {
                        register(name.as_str(), anonymous_component(call));
                    }
                }
                AstKind::AssignmentExpression(assignment) => {
                    if assignment.operator.is_assign()
                        && let AssignmentTarget::AssignmentTargetIdentifier(target) =
                            &assignment.left
                        && let Expression::CallExpression(call) =
                            assignment.right.without_parentheses()
                    {
                        register(target.name.as_str(), anonymous_component(call));
                    }
                    // `name.displayName = ...`, with any assignment operator
                    if let AssignmentTarget::StaticMemberExpression(member) = &assignment.left
                        && member.property.name == "displayName"
                        && let Expression::Identifier(object) = member.object.without_parentheses()
                    {
                        named.insert(object.name.as_str());
                    }
                }
                _ => {}
            }
        }
        for (name, span) in missing {
            if !named.contains(name) {
                ctx.diagnostic(
                    OxcDiagnostic::warn("Add missing 'displayName' for component.")
                        .with_label(span),
                );
            }
        }
    }
}

/// The function without a name that `memo` or `forwardRef` wraps in this call, if any.
fn anonymous_component(call: &CallExpression<'_>) -> Option<Span> {
    let argument = match unchained_callee_name(&call.callee)? {
        "forwardRef" => first(call)?,
        "memo" => match first(call)? {
            // `memo(forwardRef(...))`
            Expression::CallExpression(inner)
                if unchained_callee_name(&inner.callee) == Some("forwardRef") =>
            {
                return anonymous(first(inner)?);
            }
            argument => argument,
        },
        _ => return None,
    };
    anonymous(argument)
}

fn first<'a, 'b>(call: &'b CallExpression<'a>) -> Option<&'b Expression<'a>> {
    call.arguments.first()?.as_expression().map(Expression::without_parentheses)
}

/// The span of an arrow function, or of a function expression without a name.
fn anonymous(component: &Expression<'_>) -> Option<Span> {
    match component {
        Expression::ArrowFunctionExpression(arrow) => Some(arrow.span),
        Expression::FunctionExpression(function) if function.id.is_none() => Some(function.span),
        _ => None,
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoMissingComponentDisplayName>();
}
