use oxc_ast::{
    AstKind,
    ast::{BindingPattern, CallExpression, Expression, ImportDeclaration, MemberExpression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::storybook::{imports_name, is_identifier_name},
    fixer::{RuleFix, RuleFixer},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct AwaitInteractions;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires interactions in a story to be awaited.
    ///
    /// ### Why is this bad?
    ///
    /// Without `await` the next step can run before the interaction is done, and the
    /// interactions panel loses track of it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// Default.play = async () => {
    ///   userEvent.click(button);
    /// };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// Default.play = async () => {
    ///   await userEvent.click(button);
    /// };
    /// ```
    AwaitInteractions,
    storybook,
    correctness,
    fix_suggestion,
    version = "1.100.0",
    short_description = "Require interactions to be awaited.",
);

impl Rule for AwaitInteractions {
    fn run_once<'a>(&self, ctx: &LintContext<'a>) {
        if !uses_storybook(ctx) {
            return;
        }
        for node in ctx.nodes() {
            let AstKind::CallExpression(call) = node.kind() else { continue };
            // ESLint sees no parentheses
            let mut parents = ctx
                .nodes()
                .ancestor_kinds(node.id())
                .filter(|kind| !matches!(kind, AstKind::ParenthesizedExpression(_)));
            let parent = parents.next();
            if matches!(
                parent,
                Some(
                    AstKind::ArrowFunctionExpression(_)
                        | AstKind::ReturnStatement(_)
                        | AstKind::AwaitExpression(_)
                )
            ) || matches!(parents.next(), Some(AstKind::AwaitExpression(_)))
            {
                continue;
            }
            if let Some(method) = awaited_method(call) {
                report(call, node, method, ctx);
            }
        }
    }
}

/// Whether the file's interactions are those of Storybook. The last `import` decides, and any
/// variable declared after it that is `userEvent` or a pattern turns the rule off.
fn uses_storybook(ctx: &LintContext<'_>) -> bool {
    let mut uses = true;
    for node in ctx.nodes() {
        match node.kind() {
            AstKind::ImportDeclaration(import) => uses = is_storybook_import(import),
            AstKind::VariableDeclarator(declarator) => {
                uses &= matches!(&declarator.id, BindingPattern::BindingIdentifier(id)
                    if id.name != "userEvent");
            }
            _ => {}
        }
    }
    uses
}

/// Whether it imports `userEvent` or `expect` from a Storybook package.
fn is_storybook_import(import: &ImportDeclaration<'_>) -> bool {
    let source = import.source.value.as_str();
    let user_event = matches!(
        source,
        Some("@storybook/testing-library" | "@storybook/test" | "storybook/test")
    ) && import.specifiers.iter().flatten().any(|specifier| {
        matches!(specifier, oxc_ast::ast::ImportDeclarationSpecifier::ImportSpecifier(specifier)
            if is_identifier_name(&specifier.imported, "userEvent")
                && specifier.local.name == "userEvent")
    });
    user_event
        || (matches!(source, Some("@storybook/jest" | "@storybook/test" | "storybook/test"))
            && imports_name(import, "expect"))
}

/// The name that the report gives, if the call has to be awaited.
fn awaited_method<'a>(call: &CallExpression<'a>) -> Option<&'a str> {
    let should_await = |name: &str| {
        matches!(
            name,
            "waitFor"
                | "waitForElementToBeRemoved"
                | "wait"
                | "waitForElement"
                | "waitForDomChange"
                | "userEvent"
                | "play"
        ) || name.starts_with("findBy")
    };
    let callee = call.callee.without_parentheses();
    if let Some(member) = callee.as_member_expression() {
        if let Expression::Identifier(object) = member.object().without_parentheses()
            && should_await(&object.name)
        {
            return Some(object.name.as_str());
        }
        let property = identifier_property(member)?;
        // `expect(a).toBe(b)` counts too
        let on_expect = matches!(member.object().without_parentheses(), Expression::CallExpression(inner)
            if matches!(inner.callee.without_parentheses(), Expression::Identifier(name)
                if name.name == "expect"));
        return (should_await(property) || on_expect).then_some(property);
    }
    match callee {
        Expression::TSNonNullExpression(wrapper) => wrapper
            .expression
            .without_parentheses()
            .as_member_expression()
            .and_then(identifier_property)
            .filter(|property| should_await(property)),
        Expression::Identifier(name) => {
            should_await(&name.name).then_some(name.name.as_str())
        }
        _ => None,
    }
}

/// The property of a member, when ESTree has an `Identifier` there, computed or not.
fn identifier_property<'a>(member: &MemberExpression<'a>) -> Option<&'a str> {
    match member {
        MemberExpression::StaticMemberExpression(member) => Some(member.property.name.as_str()),
        MemberExpression::ComputedMemberExpression(member) => {
            match member.expression.without_parentheses() {
                Expression::Identifier(property) => Some(property.name.as_str()),
                _ => None,
            }
        }
        MemberExpression::PrivateFieldExpression(_) => None,
    }
}

fn report<'a>(
    call: &CallExpression<'a>,
    node: &AstNode<'a>,
    method: &str,
    ctx: &LintContext<'a>,
) {
    // The function around the call has to be `async`
    let function = ctx.nodes().ancestor_kinds(node.id()).find_map(|kind| match kind {
        AstKind::ArrowFunctionExpression(arrow) => Some((arrow.span.start, arrow.r#async)),
        AstKind::Function(function) => Some((function.span.start, function.r#async)),
        _ => None,
    });
    let make_async = function.and_then(|(start, is_async)| (!is_async).then_some(start));
    let fix = |fixer: &RuleFixer<'_, 'a>| -> RuleFix {
        let add_await = fixer.insert_text_before_range(call.span, "await ");
        let Some(start) = make_async else { return add_await };
        let mut fix = fixer.new_fix_with_capacity(2);
        fix.push(add_await);
        fix.push(fixer.insert_text_before_range(Span::empty(start), "async "));
        fix
    };
    ctx.diagnostics_with_multiple_fixes(
        OxcDiagnostic::warn(format!("Interaction should be awaited: {method}"))
            .with_label(call.span()),
        (FixKind::Fix, |fixer: RuleFixer<'_, 'a>| fix(&fixer).with_message("Add `await`")),
        (FixKind::Suggestion, |fixer: RuleFixer<'_, 'a>| {
            fix(&fixer).with_message("Add `await` to method")
        }),
    );
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<AwaitInteractions>();
}
