use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct NoLabelVar;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a label with the name of a variable.
    ///
    /// ### Why is this bad?
    ///
    /// A reader can take `break name` for a use of the variable.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// var x = foo;
    /// x: for (;;) { break x; }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// var x = foo;
    /// outer: for (;;) { break outer; }
    /// ```
    NoLabelVar,
    eslint,
    style,
    version = "1.100.0",
    short_description = "Disallow labels that share a name with a variable.",
);

impl Rule for NoLabelVar {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::LabeledStatement(statement) = node.kind() else { return };
        let name = statement.label.name.as_str();
        let scopes = ctx.scope_manager();
        // The scope manager only holds the globals that the file mentions
        if scopes.variable_by_name(scopes.scope_of(node.id(), ctx), name).is_some()
            || scopes.has_undeclared_global(name, ctx)
        {
            ctx.diagnostic(
                OxcDiagnostic::warn("Found identifier with same name as label.")
                    .with_label(statement.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoLabelVar>();
}
