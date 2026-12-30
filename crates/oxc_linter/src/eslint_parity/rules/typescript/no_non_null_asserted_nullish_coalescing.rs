use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::GetSpan;
use oxc_syntax::operator::LogicalOperator;

use crate::{
    AstNode, context::LintContext, eslint_parity::utils::scope_manager::DefinitionKind, rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoNonNullAssertedNullishCoalescing;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a non-null assertion on the left side of `??`.
    ///
    /// ### Why is this bad?
    ///
    /// `??` handles `null` and `undefined`, so the `!` says the opposite of what the code does.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// foo! ?? bar;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// foo ?? bar;
    /// ```
    NoNonNullAssertedNullishCoalescing,
    typescript,
    restriction,
    tokens,
    suggestion,
    version = "1.100.0",
    short_description = "Disallow non-null assertions in the left operand of a `??`.",
);

impl Rule for NoNonNullAssertedNullishCoalescing {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::LogicalExpression(logical) = node.kind() else { return };
        if logical.operator != LogicalOperator::Coalesce {
            return;
        }
        let Expression::TSNonNullExpression(assertion) = logical.left.without_parentheses() else {
            return;
        };
        // A variable that nothing has written yet may need the `!`
        if let Expression::Identifier(identifier) = assertion.expression.without_parentheses()
            && is_unassigned(
                identifier.name.as_str(),
                assertion.node_id.get(),
                assertion.span.end,
                ctx,
            )
        {
            return;
        }
        let source_code = ctx.source_code();
        let Some(mark) = source_code.token_before_of(assertion.span.end, Kind::Bang) else {
            return;
        };
        ctx.diagnostic_with_suggestion(
            OxcDiagnostic::warn(
                "The nullish coalescing operator is designed to handle undefined and null - using a non-null assertion is not needed.",
            )
            .with_label(assertion.span()),
            |fixer| fixer.delete_range(mark.span()).with_message("Remove the non-null assertion."),
        );
    }
}

/// Whether the name means a variable that no write or first value comes before.
///
/// @param `end` - Where the assertion ends. Only what ends before that counts.
fn is_unassigned(name: &str, node: oxc_semantic::NodeId, end: u32, ctx: &LintContext) -> bool {
    let manager = ctx.scope_manager();
    let Some(variable) = manager.variable_by_name(manager.scope_of(node, ctx), name) else {
        return false;
    };
    let variable = &manager.variables[variable];
    let is_written = variable.references.iter().any(|reference| {
        let reference = &manager.references[*reference];
        reference.is_write && reference.identifier.span.end < end
    });
    let is_declared_with_value = variable.defs.iter().any(|definition| {
        definition.kind == DefinitionKind::Variable
            && matches!(
                ctx.nodes().kind(definition.node),
                AstKind::VariableDeclarator(declarator)
                    if (declarator.definite || declarator.init.is_some()) && declarator.span.end < end
            )
    });
    !is_written && !is_declared_with_value
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoNonNullAssertedNullishCoalescing>();
}
