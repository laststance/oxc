use oxc_ast::{
    AstKind,
    ast::{BinaryOperator, Expression, ImportDeclarationSpecifier, ModuleExportName},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::{ContextHost, LintContext},
    eslint_parity::utils::eslint_react::{
        Settings, ancestors, expression_kind, is_api, is_api_call,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoMisusedCaptureOwnerStack;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a check for development around `captureOwnerStack`, and disallows importing it by name.
    ///
    /// ### Why is this bad?
    ///
    /// React only has `captureOwnerStack` in development. A named import of it breaks the production
    /// build, and a call without a check crashes there.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// import { captureOwnerStack } from "react";
    ///
    /// console.log(captureOwnerStack());
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// import * as React from "react";
    ///
    /// if (process.env.NODE_ENV !== "production") {
    ///   console.log(React.captureOwnerStack());
    /// }
    /// ```
    NoMisusedCaptureOwnerStack,
    eslint_react,
    correctness,
    alias = "x-no-misused-capture-owner-stack",
    version = "1.100.0",
    short_description = "Disallow wrong uses of `captureOwnerStack`.",
);

impl Rule for NoMisusedCaptureOwnerStack {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::CallExpression(call) => {
                if is_api_call(node.kind(), "captureOwnerStack", ctx)
                    && !ancestors(node.kind(), ctx).any(|kind| is_development_check(kind, ctx))
                {
                    ctx.diagnostic(
                        OxcDiagnostic::warn(r#"Don't call 'captureOwnerStack' directly. Use 'if (process.env.NODE_ENV !== "production") {...}' to conditionally access it."#)
                            .with_label(call.span),
                    );
                }
            }
            AstKind::ImportDeclaration(import) => {
                let Some(specifiers) = &import.specifiers else { return };
                if import.source.value != Settings::from_context(ctx).import_source {
                    return;
                }
                for specifier in specifiers {
                    if let ImportDeclarationSpecifier::ImportSpecifier(it) = specifier
                        && let ModuleExportName::IdentifierName(imported) = &it.imported
                        && imported.name == "captureOwnerStack"
                    {
                        ctx.diagnostic(
                            OxcDiagnostic::warn("Don't use named imports of 'captureOwnerStack' in files that are bundled for development and production. Use a namespace import instead.")
                                .with_label(it.span),
                        );
                    }
                }
            }
            _ => {}
        }
    }

    fn should_run(&self, ctx: &ContextHost) -> bool {
        ctx.source_text().contains("captureOwnerStack")
    }
}

/// Whether a node is `if (process.env.NODE_ENV !== "production")`. The `else` counts too.
fn is_development_check<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
    let AstKind::IfStatement(statement) = node else { return false };
    let AstKind::BinaryExpression(test) = expression_kind(&statement.test) else { return false };
    let is_node_env = |side: &'a Expression<'a>| {
        is_api(AstKind::from_expression(side), "process.env.NODE_ENV", ctx)
    };
    let string = |side: &'a Expression<'a>| match expression_kind(side) {
        AstKind::StringLiteral(it) => Some(it),
        _ => None,
    };
    if test.operator != BinaryOperator::StrictInequality {
        return false;
    }
    let value = if is_node_env(&test.left)
        && let Some(value) = string(&test.right)
    {
        Some(value)
    } else {
        string(&test.left).filter(|_| is_node_env(&test.right))
    };
    value.is_some_and(|value| value.value == "production")
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoMisusedCaptureOwnerStack>();
}
