use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{ast_utils::modifying_references, scope_manager::DefinitionKind},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoFuncAssign;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows assigning to the name of a function declaration or of a named function.
    ///
    /// ### Why is this bad?
    ///
    /// It is most often a mistake, and inside a named function expression it does nothing.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// function foo() {}
    /// foo = bar;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// let foo = function () {};
    /// foo = bar;
    /// ```
    NoFuncAssign,
    eslint,
    correctness,
    version = "1.100.0",
    short_description = "Disallow reassigning `function` declarations.",
);

impl Rule for NoFuncAssign {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        // An overload has no body and is another node in ESTree
        if !matches!(node.kind(), AstKind::Function(function) if function.body.is_some()) {
            return;
        }
        let scopes = ctx.scope_manager();
        for variable in scopes.declared_variables(node.id()) {
            // A `var` in front of the function makes it a variable
            let is_function = scopes.variables[*variable]
                .defs
                .first()
                .is_some_and(|definition| definition.kind == DefinitionKind::FunctionName);
            if !is_function {
                continue;
            }
            for reference in modifying_references(scopes, *variable) {
                ctx.diagnostic(
                    OxcDiagnostic::warn(format!("'{}' is a function.", reference.identifier.name))
                        .with_label(reference.identifier.span),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoFuncAssign>();
}
