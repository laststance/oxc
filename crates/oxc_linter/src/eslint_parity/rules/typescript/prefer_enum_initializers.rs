use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{AstNode, context::LintContext, fixer::RuleFixer, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct PreferEnumInitializers;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a value for every enum member.
    ///
    /// ### Why is this bad?
    ///
    /// A member without one gets its value from its place, so adding a member changes the others.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// enum Status {
    ///   Open,
    ///   Close,
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// enum Status {
    ///   Open = 'Open',
    ///   Close = 'Close',
    /// }
    /// ```
    PreferEnumInitializers,
    typescript,
    pedantic,
    suggestion,
    version = "1.100.0",
    short_description = "Require each enum member value to be explicitly initialized.",
);

impl Rule for PreferEnumInitializers {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::TSEnumDeclaration(declaration) = node.kind() else { return };
        for (index, member) in declaration.body.members.iter().enumerate() {
            if member.initializer.is_some() {
                continue;
            }
            let name = ctx.source_range(member.span);
            let fixer = RuleFixer::new(FixKind::Suggestion, ctx);
            ctx.diagnostic_with_suggestions(
                OxcDiagnostic::warn(format!(
                    "The value of the member '{name}' should be explicitly defined."
                ))
                .with_label(member.span),
                [index.to_string(), (index + 1).to_string(), format!("'{name}'")].map(|value| {
                    fixer
                        .replace(member.span, format!("{name} = {value}"))
                        .with_message(format!("Can be fixed to {name} = {value}"))
                }),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferEnumInitializers>();
}
